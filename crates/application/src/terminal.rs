//! Terminal : émulation par alacritty_terminal, dessin et saisie par egui.
use alacritty_terminal::{
    event::{Event as TermEvent, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Direction, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, Term, TermMode, cell::Flags, color::Colors, search::RegexSearch},
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb},
};
use connexions::{Input, Inputs};
use eframe::egui::{
    self, Align2, Color32, Event, EventFilter, FontFamily, FontId, Key, Modifiers, PointerButton,
    Pos2, Rect, Sense, Stroke, Vec2, output::IMEOutput, pos2, vec2,
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Familles de polices déclarées par `theme::install`.
pub const BOLD: &str = "gras";
pub const ITALIC: &str = "italique";

/// Apparence, commune à tous les terminaux.
#[derive(Clone, PartialEq)]
pub struct Look {
    /// Statistiques des bureaux à distance.
    pub stats: bool,
    pub size: f32,
    pub highlight: bool,
    pub cursor: CursorShape,
    pub background: Color32,
    pub foreground: Color32,
    pub ansi: [u32; 16],
    /// Faux si le système n'a pas de police grasse : les caractères sont alors épaissis.
    pub bold_font: bool,
}

#[derive(Clone)]
struct Proxy {
    input: Arc<Mutex<Option<UnboundedSender<Input>>>>,
    events: Arc<Mutex<Vec<TermEvent>>>,
}

impl Proxy {
    fn send(&self, message: Input) {
        if let Some(input) = &*self.input.lock().unwrap() {
            let _ = input.send(message);
        }
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => self.send(Input::Bytes(text.into_bytes())),
            // Une machine distante peut écrire dans le presse-papiers, jamais le lire.
            TermEvent::Title(_)
            | TermEvent::ResetTitle
            | TermEvent::ClipboardStore(..)
            | TermEvent::ColorRequest(..) => self.events.lock().unwrap().push(event),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size(u16, u16);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1.into()
    }
    fn screen_lines(&self) -> usize {
        self.1.into()
    }
    fn columns(&self) -> usize {
        self.0.into()
    }
}

struct Screen {
    term: Term<Proxy>,
    parser: Processor,
}

impl Screen {
    fn advance(&mut self, data: &[u8]) {
        self.parser.advance(&mut self.term, data);
    }
}

/// Côté programme : reçoit la sortie, dans n'importe quel fil.
#[derive(Clone)]
pub struct Feed {
    screen: Arc<FairMutex<Screen>>,
    ctx: egui::Context,
    folder: Arc<Mutex<Folder>>,
}

/// Dossier annoncé par le shell : « ESC ] 7 ; file://hôte/chemin » puis BEL ou « ESC \ ».
#[derive(Default)]
struct Folder {
    /// Annonce commencée dans un bloc et pas encore finie.
    part: Vec<u8>,
    path: Option<String>,
}

impl Folder {
    fn receive(&mut self, data: &[u8]) {
        const MARK: &[u8] = b"\x1b]7;";
        let joined;
        let mut data = if self.part.is_empty() {
            data
        } else {
            self.part.extend(data);
            joined = std::mem::take(&mut self.part);
            &joined
        };
        while let Some(at) = data.iter().position(|b| *b == 0x1b) {
            data = &data[at..];
            if !data.starts_with(MARK) {
                if MARK.starts_with(data) {
                    self.part = data.into();
                    return;
                }
                data = &data[1..];
                continue;
            }
            let end = data[1..].iter().position(|b| matches!(b, 7 | 0x1b));
            let Some(end) = end.map(|e| e + 1) else {
                // Un chemin ne dépasse pas 4 096 octets : au-delà, ce n'est pas une annonce.
                if data.len() < 3 * 4096 {
                    self.part = data.into();
                }
                return;
            };
            if let Some(path) = folder_path(&data[MARK.len()..end]) {
                self.path = Some(path);
            }
            data = &data[end..];
            if data[0] == 7 {
                data = &data[1..];
            }
        }
    }
}

fn folder_path(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://")?;
    let mut path = rest[rest.iter().position(|b| *b == b'/')?..].iter();
    let mut out = Vec::new();
    while let Some(&b) = path.next() {
        out.push(if b == b'%' {
            let digits = [*path.next()?, *path.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            b
        });
    }
    let path = String::from_utf8(out).ok()?;
    (!path.contains(char::is_control)).then_some(path)
}

impl Feed {
    pub fn receive(&self, data: &[u8]) {
        self.folder.lock().unwrap().receive(data);
        self.screen.lock().advance(data);
        self.ctx.request_repaint();
    }
}

pub struct Terminal {
    screen: Arc<FairMutex<Screen>>,
    ctx: egui::Context,
    proxy: Proxy,
    folder: Arc<Mutex<Folder>>,
    size: Size,
    preedit: String,
    /// Accent seul que macOS vient d'écrire faute de lettre à combiner.
    dead_key: Option<String>,
    scroll: f32,
    /// Dernière case et bouton annoncés au programme.
    reported: Option<(usize, usize)>,
    held: Option<PointerButton>,
    focused: bool,
    pub title: Option<String>,
    /// Octets tapés depuis la dernière image, pour MultiExec et les macros.
    pub typed: Vec<u8>,
    /// Texte de plusieurs lignes, à confirmer avant de le coller.
    pub paste: Option<String>,
}

impl Terminal {
    pub fn new(ctx: egui::Context, history: usize) -> Self {
        let size = Size(80, 24);
        let config = Config {
            scrolling_history: history,
            ..Default::default()
        };
        let proxy = Proxy {
            input: Default::default(),
            events: Default::default(),
        };
        Self {
            screen: Arc::new(FairMutex::new(Screen {
                term: Term::new(config, &size, proxy.clone()),
                parser: Processor::new(),
            })),
            ctx,
            proxy,
            folder: Arc::default(),
            size,
            preedit: String::new(),
            dead_key: None,
            scroll: 0.0,
            reported: None,
            held: None,
            focused: false,
            title: None,
            typed: Vec::new(),
            paste: None,
        }
    }

    /// Relie le terminal à un nouveau programme. L'historique affiché est gardé.
    pub fn link(&mut self) -> (Feed, Inputs) {
        let (input, output) = unbounded_channel();
        let _ = input.send(Input::Size(self.size.0, self.size.1));
        *self.proxy.input.lock().unwrap() = Some(input);
        let feed = Feed {
            screen: self.screen.clone(),
            ctx: self.ctx.clone(),
            folder: self.folder.clone(),
        };
        // Un programme plein écran coupé net laisse derrière lui ses modes : souris, écran secondaire…
        feed.receive(b"\x1b[?1049l\x1b[?1000;1002;1003;1004;1006;2004;1l\x1b[?25h\x1b[0m");
        (feed, output)
    }

    /// Met fin au programme relié.
    pub fn unlink(&self) {
        *self.proxy.input.lock().unwrap() = None;
    }

    /// Nouveau dossier du shell, rendu une seule fois.
    pub fn folder(&self) -> Option<String> {
        self.folder.lock().unwrap().path.take()
    }

    pub fn print(&self, text: &str) {
        self.screen.lock().advance(text.as_bytes());
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        self.screen.lock().term.resize(size);
        self.proxy.send(Input::Size(size.0, size.1));
    }

    /// Texte affiché et historique.
    pub fn contents(&self) -> String {
        let term = &self.screen.lock().term;
        term.bounds_to_string(
            Point::new(term.topmost_line(), Column(0)),
            Point::new(term.bottommost_line(), term.last_column()),
        )
    }

    pub fn has_selection(&self) -> bool {
        self.screen.lock().term.selection.is_some()
    }

    pub fn copy(&self) {
        if let Some(text) = self.screen.lock().term.selection_to_string() {
            self.ctx.copy_text(text);
        }
    }

    pub fn select_all(&self) {
        let term = &mut self.screen.lock().term;
        let (start, end) = (term.topmost_line(), term.bottommost_line());
        let mut s = Selection::new(
            SelectionType::Simple,
            Point::new(start, Column(0)),
            Side::Left,
        );
        s.update(Point::new(end, term.last_column()), Side::Right);
        term.selection = Some(s);
    }

    pub fn reset(&self) {
        self.screen.lock().advance(b"\x1bc");
    }

    /// Cherche depuis l'occurrence sélectionnée, sinon depuis le bas. Vrai si le texte est trouvé.
    pub fn find(&self, text: &str, up: bool) -> bool {
        let pattern: String = text
            .chars()
            .flat_map(|c| {
                (!c.is_alphanumeric() && c.is_ascii())
                    .then_some('\\')
                    .into_iter()
                    .chain([c])
            })
            .collect();
        let term = &mut self.screen.lock().term;
        let Ok(mut regex) = RegexSearch::new(&pattern) else {
            return false;
        };
        let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
        let direction = if up {
            Direction::Left
        } else {
            Direction::Right
        };
        let origin = match (&selected, up) {
            (Some(s), true) => s
                .start
                .sub(&*term, alacritty_terminal::index::Boundary::None, 1),
            (Some(s), false) => s
                .end
                .add(&*term, alacritty_terminal::index::Boundary::None, 1),
            (None, _) => Point::new(term.bottommost_line(), term.last_column()),
        };
        let Some(found) = term.search_next(&mut regex, origin, direction, Side::Left, None) else {
            term.selection = None;
            return false;
        };
        let mut s = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        s.update(*found.end(), Side::Right);
        term.selection = Some(s);
        term.scroll_to_point(*found.start());
        true
    }

    /// Saisie de l'utilisateur : ramène l'affichage en bas.
    pub fn send(&mut self, data: Vec<u8>) {
        let term = &mut self.screen.lock().term;
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        self.proxy.send(Input::Bytes(data));
    }

    pub fn paste(&mut self, text: &str) {
        let mode = *self.screen.lock().term.mode();
        self.send(encode_paste(text, mode));
    }

    /// `active` : ce terminal reçoit le clavier.
    pub fn ui(&mut self, ui: &mut egui::Ui, look: &Look, active: bool) -> egui::Response {
        let font = FontId::monospace(look.size);
        let ppp = ui.ctx().pixels_per_point();
        let cell = ui.fonts_mut(|f| vec2(f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cell = vec2((cell.x * ppp).round() / ppp, (cell.y * ppp).round() / ppp);
        let (outer, response) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        ui.painter().rect_filled(outer, 11.0, look.background);
        let rect = outer.shrink2(vec2(8.0, 6.0));

        let size = Size(
            ((rect.width() / cell.x) as u16).max(2),
            ((rect.height() / cell.y) as u16).max(1),
        );
        if size != self.size {
            self.resize(size);
        }
        self.program_events(look);

        // Seul le terminal actif prend le clavier ; un champ de texte ouvert à côté le garde.
        if active && ui.memory(|m| m.focused().is_none()) || response.clicked() {
            response.request_focus();
        } else if !active && response.has_focus() {
            response.surrender_focus();
        }
        let focused = response.has_focus() && ui.input(|i| i.focused);
        let mode = *self.screen.lock().term.mode();
        if focused != self.focused {
            self.focused = focused;
            if mode.contains(TermMode::FOCUS_IN_OUT) {
                let report = if focused { b"\x1b[I" } else { b"\x1b[O" };
                self.proxy.send(Input::Bytes(report.to_vec()));
            }
        }
        if response.has_focus() {
            // Tabulation, flèches et Échap vont au programme, pas à la navigation d'egui.
            let filter = EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
            for event in ui.input(|i| i.events.clone()) {
                self.event(event);
            }
        }
        // Comme dans xterm, Maj garde la souris pour la sélection.
        if mode.intersects(TermMode::MOUSE_MODE) && !ui.input(|i| i.modifiers.shift) {
            self.report_mouse(ui, &response, rect, cell, mode);
        } else {
            self.select(ui, &response, rect, cell);
        }
        self.wheel(ui, &response, rect, cell);
        self.paint(ui, rect, cell, look, focused);
        response
    }

    /// Vrai si le programme gère lui-même la souris : pas de menu contextuel, sauf avec Maj.
    pub fn owns_mouse(&self) -> bool {
        self.screen
            .lock()
            .term
            .mode()
            .intersects(TermMode::MOUSE_MODE)
    }

    fn program_events(&mut self, look: &Look) {
        let events = std::mem::take(&mut *self.proxy.events.lock().unwrap());
        for event in events {
            match event {
                TermEvent::Title(t) => {
                    // Windows annonce le chemin du programme : « C:\…\powershell.exe ».
                    let name = t.strip_suffix(".exe").and_then(|p| p.rsplit('\\').next());
                    self.title =
                        Some(name.unwrap_or(&t).to_owned()).filter(|t| !t.trim().is_empty());
                }
                TermEvent::ResetTitle => self.title = None,
                TermEvent::ClipboardStore(_, text) => self.ctx.copy_text(text),
                TermEvent::ColorRequest(index, format) => {
                    let screen = self.screen.lock();
                    let c = screen.term.colors()[index].map_or_else(
                        || {
                            let color = match index {
                                0..256 => Color::Indexed(index as u8),
                                _ if index == NamedColor::Background as usize => {
                                    Color::Named(NamedColor::Background)
                                }
                                _ => Color::Named(NamedColor::Foreground),
                            };
                            rgb(color, look, screen.term.colors())
                        },
                        |c| Color32::from_rgb(c.r, c.g, c.b),
                    );
                    drop(screen);
                    let reply = format(Rgb {
                        r: c.r(),
                        g: c.g(),
                        b: c.b(),
                    });
                    self.proxy.send(Input::Bytes(reply.into_bytes()));
                }
                _ => {}
            }
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                if !text.is_empty() {
                    self.dead_key = Some(text.clone());
                }
                self.preedit = text;
                return;
            }
            Event::Ime(egui::ImeEvent::Commit(text)) => {
                self.preedit.clear();
                // Seul un accent écrit tel quel annonce une touche perdue, voir plus bas.
                let alone = matches!(&*text, "^" | "`" | "´" | "¨" | "~" | "˜" | "ˆ");
                self.dead_key = self.dead_key.take().filter(|d| alone && *d == text);
                self.type_in(text.into_bytes());
                return;
            }
            Event::Copy => {
                self.copy();
                return;
            }
            Event::Paste(ref text) if text.trim_end_matches(['\r', '\n']).contains('\n') => {
                self.paste = Some(text.clone());
                return;
            }
            _ => {}
        }
        let mode = *self.screen.lock().term.mode();
        let data = match event {
            // « ^ » puis Retour arrière, Entrée ou une flèche : macOS écrit l'accent seul, et winit
            // perd l'appui sur la seconde touche. Seul son relâchement arrive ; il en tient lieu.
            Event::Key {
                key,
                pressed: false,
                modifiers,
                ..
            } if self.dead_key.is_some() => encode_key(key, modifiers, mode),
            Event::Key { pressed: false, .. } => return,
            Event::Key { .. } | Event::Text(_) => {
                self.dead_key = None;
                encode(&event, mode)
            }
            _ => encode(&event, mode),
        };
        if let Some(data) = data {
            self.dead_key = None;
            self.type_in(data);
        }
    }

    fn type_in(&mut self, data: Vec<u8>) {
        self.typed.extend(&data);
        self.send(data);
    }

    fn at(&self, pos: Pos2, rect: Rect, cell: Vec2) -> (usize, usize, Side) {
        let p = (pos - rect.min) / cell;
        let col = (p.x.max(0.0) as usize).min(usize::from(self.size.0) - 1);
        let line = (p.y.max(0.0) as usize).min(usize::from(self.size.1) - 1);
        // Au-delà du bord droit, la dernière case est prise en entier.
        let right = p.x >= f32::from(self.size.0) || p.x >= 0.0 && p.x.fract() >= 0.5;
        (col, line, if right { Side::Right } else { Side::Left })
    }

    fn report_mouse(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        cell: Vec2,
        mode: TermMode,
    ) {
        for event in ui.input(|i| i.events.clone()) {
            let (pos, code, pressed, m) = match event {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let Some(code) = button_code(button) else {
                        continue;
                    };
                    if pressed && !response.contains_pointer() || !pressed && self.held.is_none() {
                        continue;
                    }
                    self.held = pressed.then_some(button);
                    (pos, code, pressed, modifiers)
                }
                Event::PointerMoved(pos) => {
                    let held = self.held.and_then(button_code);
                    let wanted = mode.contains(TermMode::MOUSE_MOTION)
                        && (held.is_some() || response.contains_pointer())
                        || mode.contains(TermMode::MOUSE_DRAG) && held.is_some();
                    let (col, line, _) = self.at(pos, rect, cell);
                    if !wanted || self.reported == Some((col, line)) {
                        continue;
                    }
                    (pos, 32 + held.unwrap_or(3), true, ui.input(|i| i.modifiers))
                }
                _ => continue,
            };
            let (col, line, _) = self.at(pos, rect, cell);
            self.reported = Some((col, line));
            if let Some(data) = encode_mouse(code, pressed, m, col, line, mode) {
                self.proxy.send(Input::Bytes(data));
            }
        }
    }

    fn wheel(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect, cell: Vec2) {
        if !response.hovered() {
            return;
        }
        self.scroll += ui.input(|i| i.smooth_scroll_delta().y) / cell.y;
        let lines = self.scroll.trunc();
        self.scroll -= lines;
        if lines == 0.0 {
            return;
        }
        let (up, count) = (lines > 0.0, lines.abs() as usize);
        let m = ui.input(|i| i.modifiers);
        let term = &mut self.screen.lock().term;
        let mode = *term.mode();
        let step = if mode.intersects(TermMode::MOUSE_MODE) && !m.shift {
            let pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(rect.min);
            let (col, line, _) = self.at(pos, rect, cell);
            encode_mouse(if up { 64 } else { 65 }, true, m, col, line, mode)
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            // less, man… sans gestion de la souris : la molette vaut les flèches.
            let key = if up { Key::ArrowUp } else { Key::ArrowDown };
            encode_key(key, Modifiers::NONE, mode)
        } else {
            term.scroll_display(Scroll::Delta(lines as i32));
            None
        };
        if let Some(step) = step {
            self.proxy.send(Input::Bytes(step.repeat(count)));
        }
    }

    fn select(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect, cell: Vec2) {
        let Some(pos) = response.interact_pointer_pos() else {
            return;
        };
        if !response.is_pointer_button_down_on() && !response.clicked() {
            return;
        }
        if ui.input(|i| i.pointer.button_down(PointerButton::Secondary)) {
            return;
        }
        // Un glissement n'est reconnu qu'après quelques points : la sélection part de l'appui.
        let from = ui
            .input(|i| i.pointer.press_origin())
            .filter(|_| response.drag_started())
            .unwrap_or(pos);
        let (col, line, side) = self.at(from, rect, cell);
        let term = &mut self.screen.lock().term;
        let offset = term.grid().display_offset() as i32;
        let point = Point::new(Line(line as i32 - offset), Column(col));
        let kind = if response.triple_clicked() {
            Some(SelectionType::Lines)
        } else if response.double_clicked() {
            Some(SelectionType::Semantic)
        } else if response.drag_started() {
            Some(SelectionType::Simple)
        } else {
            None
        };
        if let Some(kind) = kind {
            term.selection = Some(Selection::new(kind, point, side));
        } else if response.dragged() {
            if let Some(s) = &mut term.selection {
                s.update(point, side);
            }
            // Au-delà du bord : l'historique défile.
            let step = i32::from(pos.y < rect.top()) - i32::from(pos.y > rect.bottom());
            if step != 0 {
                term.scroll_display(Scroll::Delta(step));
                ui.ctx().request_repaint();
            }
        } else if response.clicked() {
            term.selection = None;
        }
    }

    fn paint(&self, ui: &egui::Ui, rect: Rect, cell: Vec2, look: &Look, focused: bool) {
        struct Glyph {
            col: usize,
            c: char,
            fg: Color32,
            bg: Color32,
            underline: bool,
            strike: bool,
            bold: bool,
            italic: bool,
            default_fg: bool,
        }
        let painter = ui.painter_at(rect);
        let family = |name: &str| FontId::new(look.size, FontFamily::Name(name.into()));
        let (font, bold, italic) = (FontId::monospace(look.size), family(BOLD), family(ITALIC));

        // Le verrou est rendu avant de dessiner : la réception n'attend pas l'affichage.
        let mut screen = self.screen.lock();
        let Screen { term, parser } = &mut *screen;
        // Affichage groupé demandé puis jamais terminé par le programme : le montrer à l'échéance.
        if let Some(limit) = parser.sync_timeout().sync_timeout() {
            match limit.checked_duration_since(Instant::now()) {
                Some(wait) => ui.ctx().request_repaint_after(wait),
                None => parser.stop_sync(term),
            }
        }
        let content = term.renderable_content();
        let (offset, mode, cursor) = (content.display_offset as i32, content.mode, content.cursor);
        let mut rows: Vec<Vec<Glyph>> = (0..term.screen_lines()).map(|_| Vec::new()).collect();
        for item in content.display_iter {
            let Some(row) = usize::try_from(item.point.line.0 + offset)
                .ok()
                .and_then(|r| rows.get_mut(r))
            else {
                continue;
            };
            let f = item.cell.flags;
            if f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let selected = content.selection.is_some_and(|s| s.contains(item.point));
            let (mut fg, mut bg) = (
                rgb(item.cell.fg, look, content.colors),
                rgb(item.cell.bg, look, content.colors),
            );
            if f.contains(Flags::INVERSE) {
                (fg, bg) = (bg, fg);
            }
            if f.contains(Flags::DIM) {
                fg = fg.lerp_to_gamma(bg, 0.4);
            }
            if selected {
                bg = look.background.lerp_to_gamma(SELECTION, 0.55);
            }
            row.push(Glyph {
                col: item.point.column.0,
                c: if f.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    item.cell.c
                },
                fg,
                bg,
                underline: f.intersects(Flags::ALL_UNDERLINES),
                strike: f.contains(Flags::STRIKEOUT),
                bold: f.contains(Flags::BOLD),
                italic: f.contains(Flags::ITALIC),
                default_fg: item.cell.fg == Color::Named(NamedColor::Foreground)
                    && !f.contains(Flags::INVERSE),
            });
        }
        drop(screen);

        for (r, row) in rows.iter_mut().enumerate() {
            let y = rect.top() + r as f32 * cell.y;
            let at = |col: usize| rect.left() + col as f32 * cell.x;
            if look.highlight && !mode.contains(TermMode::ALT_SCREEN) {
                let line: String = row.iter().map(|g| g.c).collect();
                let zones = coeur::coloration::highlight(&line);
                if !zones.is_empty() {
                    let starts: Vec<usize> = line.char_indices().map(|(i, _)| i).collect();
                    for (range, [r, g, b]) in zones {
                        for (glyph, start) in row.iter_mut().zip(&starts) {
                            if range.contains(start) && glyph.default_fg {
                                glyph.fg = Color32::from_rgb(r, g, b);
                            }
                        }
                    }
                }
            }
            let mut i = 0;
            while i < row.len() {
                let (first, mut j) = (&row[i], i + 1);
                while j < row.len() && row[j].bg == first.bg {
                    j += 1;
                }
                if first.bg != look.background {
                    let end = row.get(j).map_or(self.size.0 as usize, |g| g.col);
                    painter.rect_filled(
                        Rect::from_min_max(pos2(at(first.col), y), pos2(at(end), y + cell.y)),
                        0.0,
                        first.bg,
                    );
                }
                i = j;
            }
            let mut i = 0;
            while i < row.len() {
                let first = &row[i];
                let mut j = i + 1;
                // Un caractère non ASCII peut venir d'une autre police : il est placé seul, sur sa case.
                if first.c.is_ascii() {
                    while j < row.len()
                        && row[j].c.is_ascii()
                        && row[j].fg == first.fg
                        && (row[j].underline, row[j].strike, row[j].bold, row[j].italic)
                            == (first.underline, first.strike, first.bold, first.italic)
                    {
                        j += 1;
                    }
                }
                let text: String = row[i..j].iter().map(|g| g.c).collect();
                if !text.trim().is_empty() {
                    let font = match (first.bold, first.italic) {
                        (true, _) => &bold,
                        (_, true) => &italic,
                        _ => &font,
                    };
                    let shifts: &[f32] = if first.bold && !look.bold_font {
                        &[0.0, 0.5]
                    } else {
                        &[0.0]
                    };
                    let galley = run(ui, text, font, first.fg, cell.x);
                    for shift in shifts {
                        painter.galley(pos2(at(first.col) + shift, y), galley.clone(), first.fg);
                    }
                }
                for (wanted, height) in [
                    (first.underline, cell.y - 1.0),
                    (first.strike, cell.y * 0.55),
                ] {
                    if wanted {
                        painter.hline(
                            at(first.col)..=at(row[j - 1].col + 1),
                            y + height,
                            Stroke::new(1.0, first.fg),
                        );
                    }
                }
                i = j;
            }
        }

        let line = cursor.point.line.0 + offset;
        let min = rect.min + vec2(cursor.point.column.0 as f32 * cell.x, line as f32 * cell.y);
        let caret = Rect::from_min_size(min, cell);
        if mode.contains(TermMode::SHOW_CURSOR) && line < i32::from(self.size.1) {
            if focused {
                let shape = match cursor.shape {
                    CursorShape::Block => look.cursor,
                    chosen => chosen,
                };
                let bar = match shape {
                    CursorShape::Underline => caret.with_min_y(caret.bottom() - 2.0),
                    CursorShape::Beam => caret.with_max_x(caret.left() + 2.0),
                    _ => caret,
                };
                painter.rect_filled(bar, 0.0, look.foreground.gamma_multiply(0.6));
            } else {
                painter.rect_stroke(
                    caret,
                    0.0,
                    Stroke::new(1.0, look.foreground),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if !self.preedit.is_empty() {
            painter.text(min, Align2::LEFT_TOP, &self.preedit, font, look.foreground);
        }
        if focused {
            // Sans cette demande, macOS n'assemble ni les touches mortes ni les accents.
            ui.output_mut(|o| {
                o.ime = Some(IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect,
                    cursor_rect: caret,
                    should_interrupt_composition: false,
                })
            });
        }
    }
}

/// Suite de caractères calée sur la grille : la case est arrondie au pixel, pas l'avance de la police.
fn run(
    ui: &egui::Ui,
    text: String,
    font: &FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    ui.fonts_mut(|f| {
        let format = egui::TextFormat {
            extra_letter_spacing: width - f.glyph_width(font, 'M'),
            ..egui::TextFormat::simple(font.clone(), color)
        };
        let mut job = egui::text::LayoutJob::single_section(text, format);
        job.wrap.max_width = f32::INFINITY;
        f.layout_job(job)
    })
}

const SELECTION: Color32 = Color32::from_rgb(56, 132, 244);

fn rgb(color: Color, look: &Look, colors: &Colors) -> Color32 {
    let hex = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    let index = match color {
        Color::Spec(c) => return Color32::from_rgb(c.r, c.g, c.b),
        Color::Named(n) if (n as usize) < 16 => n as u8,
        Color::Named(n) => {
            // Couleur changée par le programme (OSC 10 et 11), sinon celle du thème.
            return match (colors[n], n) {
                (Some(c), _) => Color32::from_rgb(c.r, c.g, c.b),
                (None, NamedColor::Background) => look.background,
                _ => look.foreground,
            };
        }
        Color::Indexed(i) => i,
    };
    if let Some(c) = colors[usize::from(index)] {
        return Color32::from_rgb(c.r, c.g, c.b);
    }
    match index {
        0..16 => hex(look.ansi[usize::from(index)]),
        16..232 => {
            let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            let i = index - 16;
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => Color32::from_gray(8 + 10 * (index - 232)),
    }
}

fn button_code(button: PointerButton) -> Option<u8> {
    match button {
        PointerButton::Primary => Some(0),
        PointerButton::Middle => Some(1),
        PointerButton::Secondary => Some(2),
        _ => None,
    }
}

/// Souris annoncée au programme : forme SGR, sinon la forme d'origine, limitée à 223 colonnes.
fn encode_mouse(
    code: u8,
    pressed: bool,
    m: Modifiers,
    col: usize,
    line: usize,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let code = code + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.ctrl as u8;
    let (col, line) = (col + 1, line + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{col};{line}{end}").into_bytes());
    }
    let at = |v: usize| u8::try_from(v + 32).ok();
    let code = if pressed { code } else { code | 3 };
    Some(vec![0x1b, b'[', b'M', 32 + code, at(col)?, at(line)?])
}

fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    // Sans Échap, un texte collé ne peut pas terminer lui-même le collage encadré.
    let text = text
        .replace('\x1b', "")
        .replace("\r\n", "\r")
        .replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// Octets envoyés au programme pour un événement, à la manière de xterm.
fn encode(event: &Event, mode: TermMode) -> Option<Vec<u8>> {
    match event {
        Event::Text(text) => Some(text.clone().into_bytes()),
        Event::Paste(text) => Some(encode_paste(text, mode)),
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => encode_key(*key, *modifiers, mode),
        _ => None,
    }
}

fn encode_key(key: Key, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if m.mac_cmd {
        return None;
    }
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let letter = |c: char| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{c}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        })
    };
    let tilde = |n: u8| {
        Some(if modifier > 1 {
            format!("\x1b[{n};{modifier}~")
        } else {
            format!("\x1b[{n}~")
        })
    };
    let function = |c: char| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{c}")
        } else {
            format!("\x1bO{c}")
        })
    };
    let text = match key {
        Key::Enter if m.alt => Some("\x1b\r".into()),
        Key::Enter => Some("\r".into()),
        Key::Tab if m.shift => Some("\x1b[Z".into()),
        Key::Tab => Some("\t".into()),
        Key::Escape => Some("\x1b".into()),
        Key::Backspace if m.alt => Some("\x1b\x7f".into()),
        Key::Backspace => Some("\x7f".into()),
        Key::ArrowUp => letter('A'),
        Key::ArrowDown => letter('B'),
        Key::ArrowRight => letter('C'),
        Key::ArrowLeft => letter('D'),
        Key::Home => letter('H'),
        Key::End => letter('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => None,
    };
    if let Some(text) = text {
        return Some(text.into_bytes());
    }
    if !m.ctrl {
        return None; // Le caractère arrive par Event::Text.
    }
    let code = match key {
        Key::Space => 0,
        Key::OpenBracket => 0x1b,
        Key::Backslash => 0x1c,
        Key::CloseBracket => 0x1d,
        Key::Minus => 0x1f,
        _ => match key.name().as_bytes() {
            [c @ b'A'..=b'Z'] => c & 0x1f,
            _ => return None,
        },
    };
    Some(if m.alt { vec![0x1b, code] } else { vec![code] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let key = |k, m, mode| encode_key(k, m, mode).map(|v| String::from_utf8(v).unwrap());
        let none = TermMode::NONE;
        assert_eq!(key(Key::C, Modifiers::CTRL, none).unwrap(), "\x03");
        assert_eq!(key(Key::C, Modifiers::NONE, none), None);
        assert_eq!(key(Key::ArrowUp, Modifiers::NONE, none).unwrap(), "\x1b[A");
        assert_eq!(
            key(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR).unwrap(),
            "\x1bOA"
        );
        assert_eq!(
            key(Key::ArrowLeft, Modifiers::ALT, none).unwrap(),
            "\x1b[1;3D"
        );
        assert_eq!(key(Key::Delete, Modifiers::NONE, none).unwrap(), "\x1b[3~");
    }

    const LOOK: Look = Look {
        stats: false,
        size: 14.0,
        highlight: true,
        cursor: CursorShape::Block,
        background: Color32::BLACK,
        foreground: Color32::WHITE,
        ansi: [0; 16],
        bold_font: true,
    };

    struct Bench {
        ctx: egui::Context,
        terminal: Terminal,
        feed: Feed,
        input: Inputs,
    }

    impl Bench {
        fn new(text: &str) -> Self {
            let ctx = egui::Context::default();
            crate::theme::fonts(&ctx, &[]);
            let mut terminal = Terminal::new(ctx.clone(), 1000);
            let (feed, input) = terminal.link();
            feed.receive(text.as_bytes());
            let mut b = Self {
                ctx,
                terminal,
                feed,
                input,
            };
            b.frame(vec![]);
            b.frame(vec![]);
            b.sent();
            b
        }
        fn frame(&mut self, events: Vec<Event>) -> Vec<egui::OutputCommand> {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 400.0))),
                events,
                focused: true,
                ..Default::default()
            };
            let terminal = &mut self.terminal;
            let mut output = self.ctx.run_ui(raw, |ui| {
                terminal.ui(ui, &LOOK, true);
            });
            output.textures_delta.clear();
            output.platform_output.commands
        }
        fn sent(&mut self) -> String {
            let mut all = Vec::new();
            while let Ok(m) = self.input.try_recv() {
                if let Input::Bytes(b) = m {
                    all.extend(b);
                }
            }
            String::from_utf8(all).unwrap()
        }
        /// Centre d'une case.
        fn cell(&self, col: usize, line: usize) -> Pos2 {
            let font = FontId::monospace(14.0);
            let (w, h) = self.ctx.fonts_mut(|f| {
                (
                    f.glyph_width(&font, 'M').round(),
                    f.row_height(&font).round(),
                )
            });
            pos2(8.0 + (col as f32 + 0.5) * w, 6.0 + (line as f32 + 0.5) * h)
        }
        fn button(&self, pos: Pos2, pressed: bool) -> Event {
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }
        }
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }
    fn preedit(text: &str) -> Event {
        Event::Ime(egui::ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: None,
        })
    }
    fn commit(text: &str) -> Event {
        Event::Ime(egui::ImeEvent::Commit(text.into()))
    }

    #[test]
    fn lost_key_after_a_dead_key() {
        // Suites relevées sur macOS : l'appui sur la seconde touche n'y figure pas.
        let mut b = Bench::new("");
        b.frame(vec![preedit("^")]);
        b.frame(vec![preedit(""), commit("^")]);
        b.frame(vec![key(Key::Backspace, false)]);
        b.frame(vec![key(Key::X, true), Event::Text("x".into())]);
        b.frame(vec![key(Key::X, false)]);
        assert_eq!(b.sent(), "^\x7fx");
        // Accent suivi d'une espace : rien de plus.
        b.frame(vec![preedit("~")]);
        b.frame(vec![preedit(""), commit("~")]);
        b.frame(vec![key(Key::Space, false)]);
        assert_eq!(b.sent(), "~");
        // Accent combiné, puis Retour arrière ordinaire : un seul effacement.
        b.frame(vec![preedit("^")]);
        b.frame(vec![preedit(""), commit("ê")]);
        b.frame(vec![key(Key::E, false)]);
        b.frame(vec![key(Key::Backspace, true)]);
        b.frame(vec![key(Key::Backspace, false)]);
        assert_eq!(b.sent(), "ê\x7f");
    }

    #[test]
    fn full_screen_program_gets_the_mouse() {
        let mut b = Bench::new("\x1b[?1049h\x1b[?1002h\x1b[?1006h");
        let (from, to) = (b.cell(4, 2), b.cell(6, 2));
        b.frame(vec![Event::PointerMoved(from)]);
        b.frame(vec![b.button(from, true)]);
        b.frame(vec![Event::PointerMoved(to)]);
        b.frame(vec![b.button(to, false)]);
        assert_eq!(b.sent(), "\x1b[<0;5;3M\x1b[<32;7;3M\x1b[<0;7;3m");
        // Souris rendue : plus rien n'est envoyé.
        b.feed.receive(b"\x1b[?1002l");
        b.frame(vec![b.button(from, true)]);
        b.frame(vec![b.button(from, false)]);
        assert_eq!(b.sent(), "");
    }

    #[test]
    fn long_lines_stay_on_the_grid() {
        let ctx = egui::Context::default();
        crate::theme::fonts(&ctx, &systeme::system().fonts());
        let (font, mut widths) = (FontId::monospace(13.0), Vec::new());
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let text = "x".repeat(200);
                widths.push(run(ui, text, &font, Color32::WHITE, 8.0).size().x);
            });
            out.textures_delta.clear();
        }
        assert!((widths[1] - 1600.0).abs() < 1.0, "{widths:?}");
    }

    #[test]
    fn announced_folder() {
        let mut f = Folder::default();
        f.receive(
            b"abc\x1b]7;file://srv/tmp\x07\x1b[1mx\x1b]7;file://srv/home/%C3%A9t%C3%A9%20a\x1b\\$ ",
        );
        assert_eq!(f.path.take().as_deref(), Some("/home/été a"));
        // Coupée n'importe où entre deux blocs.
        for b in b"\x1b[0m\x1b]7;file:///etc\x1b\\" {
            f.receive(&[*b]);
        }
        assert_eq!(f.path.take().as_deref(), Some("/etc"));
        f.receive(b"\x1b]7;file://srv/a%0Ab\x07\x1b]7;http://x/\x07\x1b]0;titre\x07");
        assert_eq!(f.path, None);
        assert!(f.part.is_empty());
    }

    #[test]
    fn old_mouse_form() {
        let m = |p, col| encode_mouse(0, p, Modifiers::NONE, col, 0, TermMode::NONE);
        assert_eq!(m(true, 0).unwrap(), b"\x1b[M !!");
        assert_eq!(m(false, 0).unwrap(), b"\x1b[M#!!");
        assert_eq!(m(true, 300), None);
    }

    #[test]
    fn mouse_selection_is_copied() {
        let mut b = Bench::new("Bonjour été\r\n");
        let (from, to) = (
            b.cell(0, 0) - vec2(3.0, 0.0),
            b.cell(10, 0) + vec2(3.0, 0.0),
        );
        b.frame(vec![Event::PointerMoved(from)]);
        b.frame(vec![b.button(from, true)]);
        for i in 1..=4 {
            b.frame(vec![Event::PointerMoved(
                from + (to - from) * (i as f32 / 4.0),
            )]);
        }
        b.frame(vec![b.button(to, false)]);
        let copied = b.frame(vec![Event::Copy]);
        assert!(
            matches!(&copied[..], [egui::OutputCommand::CopyText(t)] if t == "Bonjour été"),
            "{copied:?}"
        );
    }

    #[test]
    fn several_lines_wait_for_a_confirmation() {
        let mut b = Bench::new("");
        b.frame(vec![Event::Paste("une\n".into())]);
        assert_eq!(b.sent(), "une\r");
        b.frame(vec![Event::Paste("une\ndeux".into())]);
        assert_eq!(b.sent(), "");
        assert_eq!(b.terminal.paste.as_deref(), Some("une\ndeux"));
    }

    #[test]
    fn finds_text_upwards_then_downwards() {
        let mut b = Bench::new("a.b 1\r\naxb\r\na.b 2\r\n");
        let line = |b: &Bench| {
            let s = b.terminal.screen.lock();
            s.term
                .selection
                .as_ref()
                .unwrap()
                .to_range(&s.term)
                .unwrap()
                .start
                .line
                .0
        };
        assert!(b.terminal.find("a.b", true));
        assert_eq!(line(&b), 2);
        assert!(b.terminal.find("a.b", true));
        assert_eq!(line(&b), 0);
        assert!(b.terminal.find("a.b", false));
        assert_eq!(line(&b), 2);
        assert!(!b.terminal.find("absent", true));
        b.frame(vec![]);
    }

    #[test]
    fn paste_cannot_escape_its_brackets() {
        assert_eq!(
            encode_paste("a\x1b[201~\nb", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[201~\rb\x1b[201~"
        );
    }
}
