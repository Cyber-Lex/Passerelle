// Pont minimal entre l'interface Swift et FreeRDP. Les rappels arrivent sur le fil de la connexion.
#pragma once
#include <stdbool.h>
#include <stdint.h>

typedef struct crdp crdp;

typedef struct {
    void *user;
    void (*connected)(void *user);
    void (*reconnecting)(void *user);
    // Dernier rappel ; message NULL si fin normale. refused : identifiants refusés par le serveur.
    void (*ended)(void *user, const char *message, bool refused);
    void (*frame)(void *user);
    void (*cursor)(void *user, const uint8_t *bgra, int width, int height, int hot_x, int hot_y); // bgra NULL : width 0 = flèche, 1 = masqué
    void (*clipboard)(void *user, const char *utf8);
    // 0 refuser, 1 mémoriser, 2 accepter cette fois
    int (*certificate)(void *user, const char *host, const char *subject, const char *issuer, const char *fingerprint, bool changed);
    // Renvoie des chaînes allouées par malloc, ou false pour abandonner.
    bool (*credentials)(void *user, const char *current_user, bool gateway, char **name, char **password);
} crdp_callbacks;

/// `argv[0]` est ignoré. Les options suivent la syntaxe de FreeRDP. `error` reçoit une chaîne statique.
crdp *crdp_start(crdp_callbacks callbacks, int argc, char **argv, const char *password, const char *config_dir, const char **error);
/// Coupe la connexion et attend la fin de son fil : à appeler hors du fil principal.
void crdp_free(crdp *c);

/// Verrouille l'image courante (BGRX, 32 bits). Appeler crdp_unlock si le résultat n'est pas NULL.
const uint8_t *crdp_lock(crdp *c, int *width, int *height, int *stride);
void crdp_unlock(crdp *c);

void crdp_mouse(crdp *c, uint16_t flags, int x, int y, bool extended);
void crdp_key(crdp *c, uint16_t mac_keycode, bool down, bool repeat);
void crdp_scancode(crdp *c, uint32_t scancode, bool down);
/// Faux si le serveur n'accepte que des codes de touche.
bool crdp_accepts_unicode(crdp *c);
void crdp_unicode(crdp *c, uint16_t unit);
void crdp_resize(crdp *c, int width, int height, int scale);
void crdp_set_clipboard(crdp *c, const char *utf8);
