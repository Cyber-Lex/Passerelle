#include "crdp.h"
#include <freerdp/freerdp.h>
#include <freerdp/channels/channels.h>
#include <freerdp/channels/cliprdr.h>
#include <freerdp/channels/disp.h>
#include <freerdp/client.h>
#include <freerdp/client/channels.h>
#include <freerdp/client/cliprdr.h>
#include <freerdp/client/cmdline.h>
#include <freerdp/client/disp.h>
#include <freerdp/gdi/gdi.h>
#include <freerdp/graphics.h>
#include <freerdp/scancode.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <winpr/sysinfo.h>
#include <winpr/input.h>
#include <winpr/string.h>
#include <winpr/user.h>

struct crdp {
    crdp_callbacks cb;
    rdpContext *context;
    pthread_t thread;
    pthread_mutex_t lock;      // image, canaux et presse-papiers
    bool image, live;          // image utilisable ; connexion établie
    CliprdrClientContext *clip;
    DispClientContext *disp;
    bool clip_ready, disp_ready;
    int want_w, want_h, want_scale, tries;
    UINT64 sent;
    char *text;                // presse-papiers local
};

typedef struct { rdpClientContext common; crdp *owner; } context_t;
typedef struct { rdpPointer base; BYTE *pixels; } pointer_t;
#define OWNER(ctx) (((context_t *)(ctx))->owner)

// MARK: image

static BOOL begin_paint(rdpContext *ctx) { ctx->gdi->primary->hdc->hwnd->invalid->null = TRUE; return TRUE; }
static BOOL end_paint(rdpContext *ctx) {
    if (!ctx->gdi->primary->hdc->hwnd->invalid->null) OWNER(ctx)->cb.frame(OWNER(ctx)->cb.user);
    return TRUE;
}
static BOOL desktop_resize(rdpContext *ctx) {
    crdp *c = OWNER(ctx);
    pthread_mutex_lock(&c->lock);
    BOOL ok = gdi_resize(ctx->gdi, freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopWidth),
                         freerdp_settings_get_uint32(ctx->settings, FreeRDP_DesktopHeight));
    pthread_mutex_unlock(&c->lock);
    c->cb.frame(c->cb.user);
    return ok;
}

const uint8_t *crdp_lock(crdp *c, int *width, int *height, int *stride) {
    pthread_mutex_lock(&c->lock);
    rdpGdi *gdi = c->image ? c->context->gdi : NULL;
    if (!gdi || !gdi->primary_buffer) { pthread_mutex_unlock(&c->lock); return NULL; }
    *width = gdi->width; *height = gdi->height; *stride = (int)gdi->stride;
    return gdi->primary_buffer;
}
void crdp_unlock(crdp *c) { pthread_mutex_unlock(&c->lock); }

// MARK: pointeur

static BOOL pointer_new(rdpContext *ctx, rdpPointer *p) {
    pointer_t *q = (pointer_t *)p;
    if (!p->width || !p->height || p->width > 384 || p->height > 384) return TRUE;
    q->pixels = calloc((size_t)p->width * p->height, 4);
    return q->pixels && freerdp_image_copy_from_pointer_data(q->pixels, PIXEL_FORMAT_BGRA32, p->width * 4, 0, 0, p->width, p->height,
        p->xorMaskData, p->lengthXorMask, p->andMaskData, p->lengthAndMask, p->xorBpp, &ctx->gdi->palette);
}
static void pointer_free(rdpContext *ctx, rdpPointer *p) { free(((pointer_t *)p)->pixels); ((pointer_t *)p)->pixels = NULL; }
static BOOL pointer_set(rdpContext *ctx, rdpPointer *p) {
    crdp *c = OWNER(ctx); pointer_t *q = (pointer_t *)p;
    c->cb.cursor(c->cb.user, q->pixels, q->pixels ? (int)p->width : 0, (int)p->height, (int)p->xPos, (int)p->yPos);
    return TRUE;
}
static BOOL pointer_null(rdpContext *ctx) { OWNER(ctx)->cb.cursor(OWNER(ctx)->cb.user, NULL, 1, 0, 0, 0); return TRUE; }
static BOOL pointer_default(rdpContext *ctx) { OWNER(ctx)->cb.cursor(OWNER(ctx)->cb.user, NULL, 0, 0, 0, 0); return TRUE; }
static BOOL pointer_position(rdpContext *ctx, UINT32 x, UINT32 y) { return TRUE; }

// MARK: presse-papiers (texte)

static UINT clip_announce(crdp *c) { // sous verrou
    CLIPRDR_FORMAT format = { .formatId = CF_UNICODETEXT };
    CLIPRDR_FORMAT_LIST list = { .common.msgType = CB_FORMAT_LIST, .numFormats = c->text ? 1 : 0, .formats = &format };
    return c->clip->ClientFormatList(c->clip, &list);
}
static UINT clip_monitor_ready(CliprdrClientContext *clip, const CLIPRDR_MONITOR_READY *ready) {
    crdp *c = clip->custom;
    CLIPRDR_GENERAL_CAPABILITY_SET general = { .capabilitySetType = CB_CAPSTYPE_GENERAL, .capabilitySetLength = 12,
        .version = CB_CAPS_VERSION_2, .generalFlags = CB_USE_LONG_FORMAT_NAMES };
    CLIPRDR_CAPABILITIES caps = { .cCapabilitiesSets = 1, .capabilitySets = (CLIPRDR_CAPABILITY_SET *)&general };
    UINT rc = clip->ClientCapabilities(clip, &caps);
    if (rc != CHANNEL_RC_OK) return rc;
    pthread_mutex_lock(&c->lock);
    c->clip_ready = true;
    rc = clip_announce(c);
    pthread_mutex_unlock(&c->lock);
    return rc;
}
static UINT clip_server_formats(CliprdrClientContext *clip, const CLIPRDR_FORMAT_LIST *list) {
    CLIPRDR_FORMAT_LIST_RESPONSE ok = { .common.msgType = CB_FORMAT_LIST_RESPONSE, .common.msgFlags = CB_RESPONSE_OK };
    UINT rc = clip->ClientFormatListResponse(clip, &ok);
    for (UINT32 i = 0; rc == CHANNEL_RC_OK && i < list->numFormats; i++) {
        if (list->formats[i].formatId != CF_UNICODETEXT) continue;
        CLIPRDR_FORMAT_DATA_REQUEST want = { .common.msgType = CB_FORMAT_DATA_REQUEST, .requestedFormatId = CF_UNICODETEXT };
        return clip->ClientFormatDataRequest(clip, &want);
    }
    return rc;
}
static UINT clip_server_data(CliprdrClientContext *clip, const CLIPRDR_FORMAT_DATA_RESPONSE *r) {
    crdp *c = clip->custom;
    if (!(r->common.msgFlags & CB_RESPONSE_OK) || !r->requestedFormatData || r->common.dataLen < 2) return CHANNEL_RC_OK;
    size_t units = r->common.dataLen / 2;
    const WCHAR *w = (const WCHAR *)r->requestedFormatData;
    size_t n = 0; while (n < units && w[n]) n++;
    char *text = n ? ConvertWCharNToUtf8Alloc(w, n, NULL) : NULL;
    if (text) { c->cb.clipboard(c->cb.user, text); free(text); }
    return CHANNEL_RC_OK;
}
static UINT clip_server_request(CliprdrClientContext *clip, const CLIPRDR_FORMAT_DATA_REQUEST *want) {
    crdp *c = clip->custom;
    pthread_mutex_lock(&c->lock);
    size_t units = 0;
    WCHAR *w = want->requestedFormatId == CF_UNICODETEXT && c->text ? ConvertUtf8ToWCharAlloc(c->text, &units) : NULL;
    pthread_mutex_unlock(&c->lock);
    CLIPRDR_FORMAT_DATA_RESPONSE r = { .common.msgType = CB_FORMAT_DATA_RESPONSE, .common.msgFlags = w ? CB_RESPONSE_OK : CB_RESPONSE_FAIL,
        .common.dataLen = w ? (UINT32)((units + 1) * 2) : 0, .requestedFormatData = (const BYTE *)w };
    UINT rc = clip->ClientFormatDataResponse(clip, &r);
    free(w);
    return rc;
}
static UINT clip_ignore_caps(CliprdrClientContext *clip, const CLIPRDR_CAPABILITIES *caps) { return CHANNEL_RC_OK; }
static UINT clip_ignore_list(CliprdrClientContext *clip, const CLIPRDR_FORMAT_LIST_RESPONSE *r) { return CHANNEL_RC_OK; }

void crdp_set_clipboard(crdp *c, const char *utf8) {
    pthread_mutex_lock(&c->lock);
    free(c->text); c->text = utf8 ? strdup(utf8) : NULL;
    if (c->clip && c->clip_ready) (void)clip_announce(c);
    pthread_mutex_unlock(&c->lock);
}

// MARK: taille

static void send_size(crdp *c) { // sous verrou
    if (!c->disp || !c->disp_ready || c->want_w < 200 || c->want_h < 200) return;
    DISPLAY_CONTROL_MONITOR_LAYOUT m = { .Flags = DISPLAY_CONTROL_MONITOR_PRIMARY, .Width = (UINT32)c->want_w & ~1u, .Height = (UINT32)c->want_h,
        .Orientation = ORIENTATION_LANDSCAPE, .DesktopScaleFactor = (UINT32)c->want_scale, .DeviceScaleFactor = 100 };
    (void)c->disp->SendMonitorLayout(c->disp, 1, &m);
    c->tries++; c->sent = GetTickCount64();
}
/// Windows ignore une taille demandée pendant l'ouverture de session : on la redemande, sans insister sans fin.
static void retry_size(crdp *c) {
    pthread_mutex_lock(&c->lock);
    const rdpSettings *s = c->context->settings;
    bool pending = c->disp && c->disp_ready && c->want_w >= 200 && c->want_h >= 200 && c->tries < 20 &&
        (freerdp_settings_get_uint32(s, FreeRDP_DesktopWidth) != ((UINT32)c->want_w & ~1u) || freerdp_settings_get_uint32(s, FreeRDP_DesktopHeight) != (UINT32)c->want_h);
    if (pending && GetTickCount64() - c->sent >= 1000) send_size(c);
    pthread_mutex_unlock(&c->lock);
}
static UINT disp_caps(DispClientContext *disp, UINT32 monitors, UINT32 a, UINT32 b) {
    crdp *c = disp->custom;
    pthread_mutex_lock(&c->lock);
    c->disp_ready = true; send_size(c);
    pthread_mutex_unlock(&c->lock);
    return CHANNEL_RC_OK;
}
void crdp_resize(crdp *c, int width, int height, int scale) {
    pthread_mutex_lock(&c->lock);
    c->want_w = width; c->want_h = height; c->want_scale = scale; c->tries = 0; send_size(c);
    pthread_mutex_unlock(&c->lock);
}

// MARK: canaux

static void channel_connected(void *ctx, const ChannelConnectedEventArgs *e) {
    crdp *c = OWNER(ctx);
    if (!strcmp(e->name, CLIPRDR_SVC_CHANNEL_NAME)) {
        CliprdrClientContext *clip = e->pInterface;
        clip->custom = c;
        clip->MonitorReady = clip_monitor_ready; clip->ServerCapabilities = clip_ignore_caps;
        clip->ServerFormatList = clip_server_formats; clip->ServerFormatListResponse = clip_ignore_list;
        clip->ServerFormatDataRequest = clip_server_request; clip->ServerFormatDataResponse = clip_server_data;
        pthread_mutex_lock(&c->lock); c->clip = clip; pthread_mutex_unlock(&c->lock);
    } else if (!strcmp(e->name, DISP_DVC_CHANNEL_NAME)) {
        DispClientContext *disp = e->pInterface;
        disp->custom = c; disp->DisplayControlCaps = disp_caps;
        pthread_mutex_lock(&c->lock); c->disp = disp; pthread_mutex_unlock(&c->lock);
    } else freerdp_client_OnChannelConnectedEventHandler(ctx, e);
}
static void channel_disconnected(void *ctx, const ChannelDisconnectedEventArgs *e) {
    crdp *c = OWNER(ctx);
    pthread_mutex_lock(&c->lock);
    bool mine = true;
    if (!strcmp(e->name, CLIPRDR_SVC_CHANNEL_NAME)) { c->clip = NULL; c->clip_ready = false; }
    else if (!strcmp(e->name, DISP_DVC_CHANNEL_NAME)) { c->disp = NULL; c->disp_ready = false; }
    else mine = false;
    pthread_mutex_unlock(&c->lock);
    if (!mine) freerdp_client_OnChannelDisconnectedEventHandler(ctx, e);
}

// MARK: connexion

static BOOL pre_connect(freerdp *instance) {
    rdpContext *ctx = instance->context;
    return freerdp_settings_set_uint32(ctx->settings, FreeRDP_OsMajorType, OSMAJORTYPE_MACINTOSH) &&
           freerdp_settings_set_uint32(ctx->settings, FreeRDP_OsMinorType, OSMINORTYPE_MACINTOSH) &&
           PubSub_SubscribeChannelConnected(ctx->pubSub, channel_connected) >= 0 &&
           PubSub_SubscribeChannelDisconnected(ctx->pubSub, channel_disconnected) >= 0;
}
static BOOL post_connect(freerdp *instance) {
    rdpContext *ctx = instance->context;
    if (!gdi_init(instance, PIXEL_FORMAT_BGRX32)) return FALSE;
    rdpPointer pointer = { .size = sizeof(pointer_t), .New = pointer_new, .Free = pointer_free, .Set = pointer_set,
        .SetNull = pointer_null, .SetDefault = pointer_default, .SetPosition = pointer_position };
    graphics_register_pointer(ctx->graphics, &pointer);
    ctx->update->BeginPaint = begin_paint; ctx->update->EndPaint = end_paint; ctx->update->DesktopResize = desktop_resize;
    crdp *c = OWNER(ctx);
    pthread_mutex_lock(&c->lock); c->image = true; pthread_mutex_unlock(&c->lock);
    return TRUE;
}
static void post_disconnect(freerdp *instance) {
    rdpContext *ctx = instance->context; crdp *c = OWNER(ctx);
    PubSub_UnsubscribeChannelConnected(ctx->pubSub, channel_connected);
    PubSub_UnsubscribeChannelDisconnected(ctx->pubSub, channel_disconnected);
    pthread_mutex_lock(&c->lock);
    c->image = false; c->clip = NULL; c->disp = NULL; c->clip_ready = c->disp_ready = false;
    gdi_free(instance);
    pthread_mutex_unlock(&c->lock);
}
static DWORD verify(freerdp *i, const char *host, UINT16 port, const char *name, const char *subject, const char *issuer, const char *print, DWORD flags) {
    crdp *c = OWNER(i->context); return (DWORD)c->cb.certificate(c->cb.user, host, subject, issuer, print, false);
}
static DWORD verify_changed(freerdp *i, const char *host, UINT16 port, const char *name, const char *subject, const char *issuer, const char *print,
                            const char *os, const char *oi, const char *of, DWORD flags) {
    crdp *c = OWNER(i->context); return (DWORD)c->cb.certificate(c->cb.user, host, subject, issuer, print, true);
}
static BOOL authenticate(freerdp *i, char **username, char **password, char **domain, rdp_auth_reason reason) {
    crdp *c = OWNER(i->context);
    if (reason == AUTH_SMARTCARD_PIN || reason == AUTH_FIDO_PIN) return FALSE;
    bool gateway = reason == GW_AUTH_HTTP || reason == GW_AUTH_RDG || reason == GW_AUTH_RPC;
    if (*username && **username && *password && **password) return TRUE;
    char *u = NULL, *p = NULL, *user = NULL, *dom = NULL;
    if (!c->cb.credentials(c->cb.user, *username, gateway, &u, &p)) return FALSE;
    BOOL ok = freerdp_parse_username(u, &user, &dom);
    free(u);
    if (!ok) { free(p); return FALSE; }
    free(*username); *username = user;
    free(*password); *password = p;
    if (dom) { free(*domain); *domain = dom; }
    return TRUE;
}

// Messages en français pour les échecs courants, et repérage des refus d'identifiants.
static const char *explain(UINT32 code, bool *refused) {
    *refused = false;
    switch (code) {
        case 0: return "Connexion impossible";
        case FREERDP_ERROR_CONNECT_LOGON_FAILURE: case FREERDP_ERROR_CONNECT_WRONG_PASSWORD: case FREERDP_ERROR_AUTHENTICATION_FAILED:
        case FREERDP_ERROR_CONNECT_NO_OR_MISSING_CREDENTIALS: *refused = true; return "Nom d'utilisateur ou mot de passe refusé.";
        case FREERDP_ERROR_CONNECT_PASSWORD_EXPIRED: case FREERDP_ERROR_CONNECT_PASSWORD_CERTAINLY_EXPIRED:
        case FREERDP_ERROR_CONNECT_PASSWORD_MUST_CHANGE: *refused = true; return "Le mot de passe a expiré : changez-le sur le serveur, puis réessayez.";
        case FREERDP_ERROR_CONNECT_ACCOUNT_LOCKED_OUT: *refused = true; return "Compte verrouillé après trop d'essais. Attendez ou contactez l'administrateur.";
        case FREERDP_ERROR_CONNECT_ACCOUNT_DISABLED: return "Ce compte est désactivé.";
        case FREERDP_ERROR_CONNECT_ACCOUNT_EXPIRED: return "Ce compte a expiré.";
        case FREERDP_ERROR_CONNECT_ACCOUNT_RESTRICTION: return "Restriction de compte : Windows refuse par exemple les mots de passe vides à distance.";
        case FREERDP_ERROR_CONNECT_LOGON_TYPE_NOT_GRANTED: return "Ce compte n'a pas le droit d'ouvrir une session à distance.";
        case FREERDP_ERROR_CONNECT_CANCELLED: return "Connexion annulée.";
        case FREERDP_ERROR_DNS_ERROR: case FREERDP_ERROR_DNS_NAME_NOT_FOUND: return "Serveur introuvable : vérifiez le nom.";
        case FREERDP_ERROR_CONNECT_FAILED: return "Le serveur ne répond pas sur ce port. S'il est sur votre réseau, vérifiez aussi que Passerelle est autorisée dans Réglages Système > Confidentialité et sécurité > Réseau local.";
        case FREERDP_ERROR_TLS_CONNECT_FAILED: return "La connexion chiffrée (TLS) a échoué ou le certificat a été refusé.";
        case FREERDP_ERROR_SECURITY_NEGO_CONNECT_FAILED: return "Aucun mode de sécurité commun. Si le serveur est ancien, essayez sans NLA.";
        case FREERDP_ERROR_CONNECT_HYBRID_REQUIRED_BY_SERVER: return "Le serveur exige NLA : activez cette option dans la session.";
        case FREERDP_ERROR_CONNECT_ACCESS_DENIED: return "Accès refusé. Avec une passerelle RDP, vérifiez son identifiant et son mot de passe.";
        default: return freerdp_get_last_error_string(code);
    }
}

static void *run(void *arg) {
    crdp *c = arg; rdpContext *ctx = c->context; freerdp *instance = ctx->instance;
    const char *message = NULL; bool refused = false;
    if (freerdp_connect(instance)) {
        pthread_mutex_lock(&c->lock); c->live = true; pthread_mutex_unlock(&c->lock);
        c->cb.connected(c->cb.user);
        UINT64 since = GetTickCount64();
        while (!freerdp_shall_disconnect_context(ctx)) {
            HANDLE handles[MAXIMUM_WAIT_OBJECTS] = { 0 };
            DWORD n = freerdp_get_event_handles(ctx, handles, MAXIMUM_WAIT_OBJECTS);
            retry_size(c);
            if (!n || WaitForMultipleObjects(n, handles, FALSE, 1000) == WAIT_FAILED) break;
            if (!freerdp_check_event_handles(ctx)) {
                if (freerdp_shall_disconnect_context(ctx)) break;
                // Un serveur qui coupe aussitôt n'est pas une panne réseau : sans ce délai, on le relancerait en boucle.
                if (GetTickCount64() - since > 10000 && freerdp_settings_get_bool(ctx->settings, FreeRDP_AutoReconnectionEnabled)) {
                    c->cb.reconnecting(c->cb.user);
                    if (client_auto_reconnect(instance)) { since = GetTickCount64(); c->cb.connected(c->cb.user); continue; }
                }
                message = freerdp_get_last_error(ctx) ? freerdp_get_last_error_string(freerdp_get_last_error(ctx)) : "Connexion interrompue";
                break;
            }
        }
        pthread_mutex_lock(&c->lock); c->live = false; pthread_mutex_unlock(&c->lock);
        if (!message && freerdp_error_info(instance) > 0xF) message = freerdp_get_error_info_string(freerdp_error_info(instance));
    } else {
        message = explain(freerdp_get_last_error(ctx), &refused);
    }
    freerdp_disconnect(instance);
    c->cb.ended(c->cb.user, message, refused);
    return NULL;
}

static BOOL client_new(freerdp *instance, rdpContext *ctx) {
    instance->PreConnect = pre_connect; instance->PostConnect = post_connect; instance->PostDisconnect = post_disconnect;
    instance->VerifyCertificateEx = verify; instance->VerifyChangedCertificateEx = verify_changed;
    instance->AuthenticateEx = authenticate;
    return TRUE;
}
static void client_free(freerdp *instance, rdpContext *ctx) {}

crdp *crdp_start(crdp_callbacks cb, int argc, char **argv, const char *password, const char *config_dir, const char **error) {
    RDP_CLIENT_ENTRY_POINTS entry = { .Size = sizeof(RDP_CLIENT_ENTRY_POINTS), .Version = RDP_CLIENT_INTERFACE_VERSION,
        .ContextSize = sizeof(context_t), .ClientNew = client_new, .ClientFree = client_free };
    crdp *c = calloc(1, sizeof *c);
    if (!c) { *error = "Mémoire insuffisante"; return NULL; }
    c->cb = cb; c->want_scale = 100;
    pthread_mutex_init(&c->lock, NULL);
    c->context = freerdp_client_context_new(&entry);
    if (!c->context) { *error = "Initialisation de FreeRDP impossible"; goto fail; }
    ((context_t *)c->context)->owner = c;
    rdpSettings *s = c->context->settings;
    if (!freerdp_settings_set_string(s, FreeRDP_ConfigPath, config_dir) ||
        freerdp_client_settings_parse_command_line(s, argc, argv, FALSE) != 0 ||
        // Coupé par défaut dans FreeRDP. Le serveur garde le dernier mot : sans son accord, l'option retombe.
        !freerdp_settings_set_bool(s, FreeRDP_UnicodeInput, TRUE)) { *error = "Réglages RDP refusés par FreeRDP"; goto fail; }
    if (password && *password && !freerdp_settings_set_string(s, FreeRDP_Password, password)) { *error = "Mémoire insuffisante"; goto fail; }
    if (pthread_create(&c->thread, NULL, run, c)) { *error = "Création du fil impossible"; goto fail; }
    return c;
fail:
    if (c->context) freerdp_client_context_free(c->context);
    pthread_mutex_destroy(&c->lock); free(c);
    return NULL;
}
void crdp_free(crdp *c) {
    freerdp_abort_connect_context(c->context);
    pthread_join(c->thread, NULL);
    freerdp_client_context_free(c->context);
    pthread_mutex_destroy(&c->lock);
    free(c->text); free(c);
}

// MARK: saisie

static rdpInput *input(crdp *c) {
    pthread_mutex_lock(&c->lock); bool ok = c->live; pthread_mutex_unlock(&c->lock);
    return ok ? c->context->input : NULL;
}
void crdp_mouse(crdp *c, uint16_t flags, int x, int y, bool extended) {
    rdpInput *in = input(c); if (!in) return;
    UINT16 px = (UINT16)(x < 0 ? 0 : x), py = (UINT16)(y < 0 ? 0 : y);
    if (extended) (void)freerdp_input_send_extended_mouse_event(in, flags, px, py);
    else (void)freerdp_input_send_mouse_event(in, flags, px, py);
}
void crdp_scancode(crdp *c, uint32_t code, bool down) {
    rdpInput *in = input(c); if (in) (void)freerdp_input_send_keyboard_event_ex(in, down, FALSE, code);
}
void crdp_key(crdp *c, uint16_t key, bool down, bool repeat) {
    rdpInput *in = input(c); if (!in) return;
    DWORD vk = GetVirtualKeyCodeFromKeycode(key, WINPR_KEYCODE_TYPE_APPLE);
    DWORD code = GetVirtualScanCodeFromVirtualKeyCode(vk, WINPR_KBD_TYPE_IBM_ENHANCED);
    if (code) (void)freerdp_input_send_keyboard_event_ex(in, down, repeat, code);
}
// xrdp annonce l'Unicode mais perd les lettres absentes de son clavier (« ê », « ï »). On le reconnaît à l'absence de NLA et à sa version
// du protocole : 0x80004, quand Windows 11 annonce 0x80011 (MS-RDPBCGR 2.2.1.2.1 et 2.2.1.4.2).
// shortcut: un Windows 7 ou 2008 sans NLA reçoit des touches de clavier français, à revoir si ses caractères sont faux.
bool crdp_accepts_unicode(crdp *c) {
    if (!input(c)) return false;
    const rdpSettings *s = c->context->settings;
    return freerdp_settings_get_bool(s, FreeRDP_UnicodeInput) &&
        ((freerdp_settings_get_uint32(s, FreeRDP_SelectedProtocol) & (0x2 | 0x8)) || freerdp_settings_get_uint32(s, FreeRDP_RdpVersion) > 0x80004);
}
void crdp_unicode(crdp *c, uint16_t unit) {
    rdpInput *in = input(c); if (!in) return;
    (void)freerdp_input_send_unicode_keyboard_event(in, 0, unit);
    (void)freerdp_input_send_unicode_keyboard_event(in, KBD_FLAGS_RELEASE, unit);
}
