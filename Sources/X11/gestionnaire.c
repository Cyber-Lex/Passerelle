/* Gestionnaire de fenêtres de l'écran X11 intégré à Passerelle, écrit d'après l'ICCCM et l'EWMH (freedesktop.org).
   Usage : gestionnaire <pid du serveur X>. Écrit « fenetres N » à chaque changement ; à la fin de son entrée
   standard (Passerelle est parti, même brutalement) il arrête le serveur X. */
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/Xatom.h>
#include <X11/cursorfont.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define TITLE 26
#define EDGE 5
#define MAXWIN 512
typedef struct { Window w, f; int x, y, cw, ch, bare, full, max, ox, oy, ow, oh, skip; char title[256]; } Win;   /* x, y : cadre ; cw, ch : contenu */
static Win wins[MAXWIN];
static int count, shown = -1, screenw, screenh, cascade;
static Display *d; static Window root, focused; static GC gc; static XFontStruct *font; static Cursor arrow, corner;
static Atom aProto, aDelete, aTake, aState, aNetName, aUtf8, aMotif, aType, aSplash, aDock, aNetState, aFull, aMaxH, aMaxV, aActive, aMoveResize, aList, aSupported, aCheck, aClose;
static struct { Win *w; int mode, px, py, x, y, cw, ch; } drag;     /* mode 1 : déplacer, 2 : redimensionner */

static int top(Win *c) { return c->bare || c->full ? 0 : TITLE; }
static int edge(Win *c) { return c->bare || c->full ? 0 : EDGE; }
static Win *find(Window w) { for (int i = 0; i < count; i++) if (wins[i].w == w || (wins[i].f && wins[i].f == w)) return &wins[i]; return NULL; }
static int ignore(Display *x, XErrorEvent *e) { (void)x; (void)e; return 0; }      /* une fenêtre peut disparaître à tout moment */

static void report(void) {
    int n = 0; Window list[MAXWIN];
    for (int i = 0; i < count; i++) { list[i] = wins[i].w; if (!wins[i].skip) n++; }
    XChangeProperty(d, root, aList, XA_WINDOW, 32, PropModeReplace, (unsigned char *)list, count);
    if (n != shown) { shown = n; printf("fenetres %d\n", n); fflush(stdout); }
}
static unsigned long atoms(Window w, Atom p, Atom type, Atom *out, unsigned long max) {
    Atom t; int f; unsigned long n = 0, left; unsigned char *v = NULL;
    if (XGetWindowProperty(d, w, p, 0, (long)max, False, type, &t, &f, &n, &left, &v) != Success || !v) return 0;
    if (f != 32) n = 0;
    if (n > max) n = max;
    memcpy(out, v, n * sizeof(Atom)); XFree(v); return n;
}
static int has(Window w, Atom p, Atom value) { Atom a[32]; unsigned long n = atoms(w, p, XA_ATOM, a, 32); while (n) if (a[--n] == value) return 1; return 0; }

/* La police intégrée est en Latin-1 : le titre UTF-8 y est ramené, « ? » pour le reste. */
static void title(Win *c) {
    Atom t; int f; unsigned long n = 0, left; unsigned char *v = NULL; char *old = NULL; size_t o = 0;
    if (XGetWindowProperty(d, c->w, aNetName, 0, 256, False, aUtf8, &t, &f, &n, &left, &v) == Success && v && n) {
        for (unsigned long i = 0; i < n && o < sizeof c->title - 1; i++) {
            unsigned char b = v[i];
            if (b < 128) c->title[o++] = (char)b;
            else if ((b == 0xC2 || b == 0xC3) && i + 1 < n) c->title[o++] = (char)(((b & 3) << 6) | (v[++i] & 63));
            else if (b >= 0xC0) c->title[o++] = '?';
        }
        c->title[o] = 0;
    } else if (XFetchName(d, c->w, &old) && old) { snprintf(c->title, sizeof c->title, "%s", old); XFree(old); }
    else c->title[0] = 0;
    if (v) XFree(v);
}
static void draw(Win *c) {
    if (!c->f || c->bare || c->full) return;
    int on = c->w == focused, w = c->cw + 2 * EDGE, len = (int)strlen(c->title);
    XSetForeground(d, gc, on ? 0x3A3D45 : 0x2A2C31); XFillRectangle(d, c->f, gc, 0, 0, w, c->ch + TITLE + EDGE);
    XSetForeground(d, gc, on ? 0xFF5F57 : 0x55585F); XFillArc(d, c->f, gc, 9, 7, 12, 12, 0, 360 * 64);
    XSetForeground(d, gc, on ? 0x28C840 : 0x55585F); XFillArc(d, c->f, gc, 29, 7, 12, 12, 0, 360 * 64);
    while (len > 0 && XTextWidth(font, c->title, len) > w - 110) len--;
    if (len > 0) { XSetForeground(d, gc, on ? 0xF0F0F2 : 0x9A9DA5); XDrawString(d, c->f, gc, (w - XTextWidth(font, c->title, len)) / 2, 17, c->title, len); }
}
static void tell(Win *c) {      /* ICCCM 4.1.5 : position réelle, relative à l'écran */
    XEvent e; memset(&e, 0, sizeof e);
    e.xconfigure = (XConfigureEvent){ .type = ConfigureNotify, .display = d, .event = c->w, .window = c->w, .x = c->x + edge(c), .y = c->y + top(c), .width = c->cw, .height = c->ch };
    XSendEvent(d, c->w, False, StructureNotifyMask, &e);
}
static void place(Win *c) {
    if (c->cw < 1) c->cw = 1;
    if (c->ch < 1) c->ch = 1;
    /* La barre de titre reste toujours à portée de souris. */
    if (!c->full && !c->bare) { if (c->y < 0) c->y = 0; if (c->y > screenh - TITLE) c->y = screenh - TITLE; if (c->x > screenw - 60) c->x = screenw - 60; if (c->x + c->cw < 60) c->x = 60 - c->cw; }
    XMoveResizeWindow(d, c->f, c->x, c->y, c->cw + 2 * edge(c), c->ch + top(c) + edge(c));
    XMoveResizeWindow(d, c->w, edge(c), top(c), c->cw, c->ch); tell(c); draw(c);
}
static void limits(Win *c, int *w, int *h) {
    XSizeHints s; long g; if (!XGetWMNormalHints(d, c->w, &s, &g)) s.flags = 0;
    int bw = s.flags & PBaseSize ? s.base_width : s.flags & PMinSize ? s.min_width : 0, bh = s.flags & PBaseSize ? s.base_height : s.flags & PMinSize ? s.min_height : 0;
    if (s.flags & PMaxSize) { if (s.max_width > 0 && *w > s.max_width) *w = s.max_width; if (s.max_height > 0 && *h > s.max_height) *h = s.max_height; }
    if (s.flags & PResizeInc) { if (s.width_inc > 1 && *w > bw) *w = bw + (*w - bw) / s.width_inc * s.width_inc; if (s.height_inc > 1 && *h > bh) *h = bh + (*h - bh) / s.height_inc * s.height_inc; }
    int mw = s.flags & PMinSize ? s.min_width : 60, mh = s.flags & PMinSize ? s.min_height : 30;
    if (*w < mw) *w = mw;
    if (*h < mh) *h = mh;
}
static void send(Window w, Atom what) {
    XEvent e; memset(&e, 0, sizeof e); e.xclient = (XClientMessageEvent){ .type = ClientMessage, .window = w, .message_type = aProto, .format = 32 };
    e.xclient.data.l[0] = (long)what; e.xclient.data.l[1] = CurrentTime; XSendEvent(d, w, False, NoEventMask, &e);
}
static int speaks(Window w, Atom what) { Atom *p; int n, yes = 0; if (XGetWMProtocols(d, w, &p, &n)) { while (n) if (p[--n] == what) yes = 1; XFree(p); } return yes; }
static void focus(Win *c) {
    Win *old = find(focused); focused = c ? c->w : None;
    if (old && old != c) { XGrabButton(d, Button1, AnyModifier, old->w, False, ButtonPressMask, GrabModeSync, GrabModeAsync, None, None); draw(old); }
    if (c) {
        XUngrabButton(d, Button1, AnyModifier, c->w); XRaiseWindow(d, c->f);
        for (int i = 0; i < count; i++) { Window p; if (XGetTransientForHint(d, wins[i].w, &p) && p == c->w) XRaiseWindow(d, wins[i].f); }
        XWMHints *h = XGetWMHints(d, c->w);
        if (!h || !(h->flags & InputHint) || h->input) XSetInputFocus(d, c->w, RevertToPointerRoot, CurrentTime);
        if (h) XFree(h);
        if (speaks(c->w, aTake)) send(c->w, aTake);
        draw(c);
    } else XSetInputFocus(d, PointerRoot, RevertToPointerRoot, CurrentTime);
    XChangeProperty(d, root, aActive, XA_WINDOW, 32, PropModeReplace, (unsigned char *)&focused, 1);
}
static void states(Win *c) {
    Atom a[3]; int n = 0; if (c->full) a[n++] = aFull; if (c->max) { a[n++] = aMaxH; a[n++] = aMaxV; }
    XChangeProperty(d, c->w, aNetState, XA_ATOM, 32, PropModeReplace, (unsigned char *)a, n);
}
static void fill(Win *c, int full, int max) {
    if (full == c->full && max == c->max) return;
    if (!c->full && !c->max) { c->ox = c->x; c->oy = c->y; c->ow = c->cw; c->oh = c->ch; }
    c->full = full; c->max = max;
    if (full || max) { c->x = c->y = 0; c->cw = screenw - 2 * edge(c); c->ch = screenh - top(c) - edge(c); } else { c->x = c->ox; c->y = c->oy; c->cw = c->ow; c->ch = c->oh; }
    place(c); states(c);
}
static void manage(Window w) {
    XWindowAttributes a; Window parent = None; long normal[2] = { NormalState, None }; long motif[5] = { 0 };
    if (find(w) || count == MAXWIN || !XGetWindowAttributes(d, w, &a) || a.override_redirect) return;
    Win *c = &wins[count]; memset(c, 0, sizeof *c); c->w = w; c->cw = a.width; c->ch = a.height; c->skip = has(w, aType, aSplash) || has(w, aType, aDock);
    c->bare = c->skip || (atoms(w, aMotif, aMotif, (Atom *)motif, 5) >= 3 && (motif[0] & 2) && !motif[2]);
    limits(c, &c->cw, &c->ch);
    if (!c->bare) { if (c->cw > screenw - 2 * EDGE) c->cw = screenw - 2 * EDGE; if (c->ch > screenh - TITLE - EDGE) c->ch = screenh - TITLE - EDGE; }
    Win *p = XGetTransientForHint(d, w, &parent) ? find(parent) : NULL; XSizeHints s; long g;
    if (p) { c->x = p->x + (p->cw - c->cw) / 2; c->y = p->y + (p->ch - c->ch) / 3; }
    else if (XGetWMNormalHints(d, w, &s, &g) && (s.flags & USPosition) && (a.x || a.y)) { c->x = a.x; c->y = a.y; }
    else { int k = cascade++ % 8 * 28; c->x = (screenw - c->cw) / 2 - 80 + k; c->y = (screenh - c->ch) / 3 - 60 + k; if (c->x < 0) c->x = k; }
    c->f = XCreateSimpleWindow(d, root, c->x, c->y, c->cw + 2 * edge(c), c->ch + top(c) + edge(c), 0, 0, 0x2A2C31);
    XSelectInput(d, c->f, SubstructureRedirectMask | SubstructureNotifyMask | ButtonPressMask | ButtonReleaseMask | ButtonMotionMask | PointerMotionMask | ExposureMask);
    XSelectInput(d, w, PropertyChangeMask); XSetWindowBorderWidth(d, w, 0); XAddToSaveSet(d, w); XReparentWindow(d, w, c->f, edge(c), top(c));
    XGrabButton(d, Button1, AnyModifier, w, False, ButtonPressMask, GrabModeSync, GrabModeAsync, None, None);
    count++; title(c); place(c); XMapWindow(d, w); XMapWindow(d, c->f);
    XChangeProperty(d, w, aState, aState, 32, PropModeReplace, (unsigned char *)normal, 2);
    if (has(w, aNetState, aFull)) fill(c, 1, 0); else if (has(w, aNetState, aMaxH)) fill(c, 0, 1);
    focus(c); report();
}
static void forget(Win *c, int alive) {
    long gone[2] = { WithdrawnState, None }; Window f = c->f, w = c->w;
    if (drag.w) drag.w = NULL, XUngrabPointer(d, CurrentTime);
    if (alive) { XReparentWindow(d, w, root, c->x, c->y); XRemoveFromSaveSet(d, w); XChangeProperty(d, w, aState, aState, 32, PropModeReplace, (unsigned char *)gone, 2); }
    *c = wins[--count]; XDestroyWindow(d, f);
    if (focused == w) { focused = None; focus(count ? &wins[count - 1] : NULL); }
    report();
}
static void begin(Win *c, int mode, int px, int py) {
    if (c->full || (mode == 2 && c->max)) return;
    drag.w = c; drag.mode = mode; drag.px = px; drag.py = py; drag.x = c->x; drag.y = c->y; drag.cw = c->cw; drag.ch = c->ch;
    XGrabPointer(d, root, False, ButtonReleaseMask | ButtonMotionMask, GrabModeAsync, GrabModeAsync, None, mode == 2 ? corner : arrow, CurrentTime);
}
static void quit(pid_t server) { if (server > 1) kill(server, SIGTERM); exit(0); }

static void handle(XEvent *e) {
    static Time last; static Window lastw; Win *c;
    switch (e->type) {
    case MapRequest: if ((c = find(e->xmaprequest.window))) { XMapWindow(d, c->w); XMapWindow(d, c->f); focus(c); } else manage(e->xmaprequest.window); break;
    case UnmapNotify: if ((c = find(e->xunmap.window)) && c->w == e->xunmap.window && (e->xunmap.event == c->f || e->xunmap.send_event)) forget(c, 1); break;
    case DestroyNotify: if ((c = find(e->xdestroywindow.window)) && c->w == e->xdestroywindow.window) forget(c, 0); break;
    case Expose: if (!e->xexpose.count && (c = find(e->xexpose.window))) draw(c); break;
    case PropertyNotify: if ((c = find(e->xproperty.window)) && (e->xproperty.atom == aNetName || e->xproperty.atom == XA_WM_NAME)) { title(c); draw(c); } break;
    case ConfigureRequest: {
        XConfigureRequestEvent *r = &e->xconfigurerequest;
        if ((c = find(r->window))) {
            if (!c->full && !c->max) { if (r->value_mask & CWWidth) c->cw = r->width; if (r->value_mask & CWHeight) c->ch = r->height; if (r->value_mask & CWX) c->x = r->x; if (r->value_mask & CWY) c->y = r->y; }
            place(c);
        } else { XWindowChanges w = { r->x, r->y, r->width, r->height, r->border_width, r->above, r->detail }; XConfigureWindow(d, r->window, (unsigned)r->value_mask, &w); }
        break; }
    case ConfigureNotify:       /* l'onglet a changé de taille */
        if (e->xconfigure.window == root) {
            screenw = e->xconfigure.width; screenh = e->xconfigure.height;
            for (int i = 0; i < count; i++) { c = &wins[i]; if (c->full || c->max) { c->cw = screenw - 2 * edge(c); c->ch = screenh - top(c) - edge(c); } place(c); }
        }
        break;
    case ButtonPress: {
        XButtonEvent *b = &e->xbutton; if (!(c = find(b->window))) break;
        focus(c);
        if (b->window == c->w) { XAllowEvents(d, ReplayPointer, CurrentTime); break; }
        if (b->button != Button1) break;
        if (b->y < TITLE && b->x < 25) { if (speaks(c->w, aDelete)) send(c->w, aDelete); else XKillClient(d, c->w); break; }
        if (b->y < TITLE && ((b->x >= 25 && b->x < 46) || (b->time - last < 350 && lastw == c->w))) { fill(c, 0, !c->max); last = 0; break; }
        last = b->time; lastw = c->w;
        if (b->y < TITLE) begin(c, 1, b->x_root, b->y_root); else if (b->x > c->cw - 12 || b->y > TITLE + c->ch - 1) begin(c, 2, b->x_root, b->y_root);
        break; }
    case MotionNotify:
        while (XCheckTypedEvent(d, MotionNotify, e)) {}
        if (drag.w) {
            int dx = e->xmotion.x_root - drag.px, dy = e->xmotion.y_root - drag.py; c = drag.w;
            if (drag.mode == 1) { if (c->max && abs(dx) + abs(dy) > 8) { fill(c, 0, 0); drag.x = e->xmotion.x_root - c->cw / 2; drag.y = 0; drag.px = e->xmotion.x_root; drag.py = e->xmotion.y_root; } else if (!c->max) { c->x = drag.x + dx; c->y = drag.y + dy; } }
            else { c->cw = drag.cw + dx; c->ch = drag.ch + dy; limits(c, &c->cw, &c->ch); }
            place(c);
        } else if ((c = find(e->xmotion.window)) && e->xmotion.window == c->f) XDefineCursor(d, c->f, !c->max && e->xmotion.y > TITLE && (e->xmotion.x > c->cw - 12 || e->xmotion.y > TITLE + c->ch - 1) ? corner : arrow);
        break;
    case ButtonRelease: if (drag.w) { drag.w = NULL; XUngrabPointer(d, CurrentTime); } break;
    case ClientMessage: {
        XClientMessageEvent *m = &e->xclient; if (!(c = find(m->window))) break;
        if (m->message_type == aNetState) {
            for (int i = 1; i < 3; i++) {
                Atom a = (Atom)m->data.l[i]; int now = a == aFull ? c->full : c->max, want = m->data.l[0] == 2 ? !now : (int)m->data.l[0];
                if (a == aFull) fill(c, want, c->max); else if (a == aMaxH || a == aMaxV) { fill(c, c->full, want); break; }
            }
        } else if (m->message_type == aActive) focus(c);
        else if (m->message_type == aClose) { if (speaks(c->w, aDelete)) send(c->w, aDelete); else XKillClient(d, c->w); }
        else if (m->message_type == aMoveResize) { if (m->data.l[2] == 8) begin(c, 1, (int)m->data.l[0], (int)m->data.l[1]); else if (m->data.l[2] < 8) begin(c, 2, (int)m->data.l[0], (int)m->data.l[1]); }
        break; }
    }
}

int main(int argc, char **argv) {
    pid_t server = argc > 1 ? (pid_t)atoi(argv[1]) : 0;
    signal(SIGPIPE, SIG_IGN); XSetErrorHandler(ignore);
    if (!(d = XOpenDisplay(NULL))) { fprintf(stderr, "écran X11 injoignable\n"); return 1; }
    int s = DefaultScreen(d); root = RootWindow(d, s); screenw = DisplayWidth(d, s); screenh = DisplayHeight(d, s);
    const char *names[] = { "WM_PROTOCOLS", "WM_DELETE_WINDOW", "WM_TAKE_FOCUS", "WM_STATE", "_NET_WM_NAME", "UTF8_STRING", "_MOTIF_WM_HINTS", "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_SPLASH", "_NET_WM_WINDOW_TYPE_DOCK",
        "_NET_WM_STATE", "_NET_WM_STATE_FULLSCREEN", "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_ACTIVE_WINDOW", "_NET_WM_MOVERESIZE", "_NET_CLIENT_LIST", "_NET_SUPPORTED", "_NET_SUPPORTING_WM_CHECK", "_NET_CLOSE_WINDOW" };
    Atom *to[] = { &aProto, &aDelete, &aTake, &aState, &aNetName, &aUtf8, &aMotif, &aType, &aSplash, &aDock, &aNetState, &aFull, &aMaxH, &aMaxV, &aActive, &aMoveResize, &aList, &aSupported, &aCheck, &aClose };
    for (int i = 0; i < 20; i++) *to[i] = XInternAtom(d, names[i], False);
    font = XLoadQueryFont(d, "fixed"); gc = XCreateGC(d, root, 0, NULL); if (!font) { fprintf(stderr, "police absente\n"); return 1; }
    XSetFont(d, gc, font->fid); arrow = XCreateFontCursor(d, XC_left_ptr); corner = XCreateFontCursor(d, XC_bottom_right_corner);
    XDefineCursor(d, root, arrow); XSetWindowBackground(d, root, 0x1E2A3A); XClearWindow(d, root);
    XSelectInput(d, root, SubstructureRedirectMask | SubstructureNotifyMask | StructureNotifyMask);
    Window check = XCreateSimpleWindow(d, root, -10, -10, 1, 1, 0, 0, 0); Atom sup[] = { aNetName, aNetState, aFull, aMaxH, aMaxV, aActive, aMoveResize, aList, aClose, aCheck };
    XChangeProperty(d, root, aCheck, XA_WINDOW, 32, PropModeReplace, (unsigned char *)&check, 1); XChangeProperty(d, check, aCheck, XA_WINDOW, 32, PropModeReplace, (unsigned char *)&check, 1);
    XChangeProperty(d, check, aNetName, aUtf8, 8, PropModeReplace, (unsigned char *)"Passerelle", 10); XChangeProperty(d, root, aSupported, XA_ATOM, 32, PropModeReplace, (unsigned char *)sup, 10);
    report();
    struct pollfd p[2] = { { ConnectionNumber(d), POLLIN, 0 }, { 0, POLLIN, 0 } };
    for (;;) {
        while (XPending(d)) { XEvent e; XNextEvent(d, &e); handle(&e); }
        if (poll(p, 2, -1) < 0) continue;
        if (p[1].revents) { char b[64]; if (read(0, b, sizeof b) <= 0) quit(server); }
        if (p[0].revents & (POLLHUP | POLLERR)) return 0;
    }
}
