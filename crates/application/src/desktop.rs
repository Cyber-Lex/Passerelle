//! Affichage d'un bureau distant : image, pointeur, clavier, souris, quel que soit le protocole.
use connexions::bureau::{
    ALT, Act, Button, CTRL, Desktop, Follow, Key as Pc, Meter, Pointer, SHIFT, special,
};
use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Event, EventFilter, ImeEvent, Key, Modifiers,
    MouseWheelUnit, PointerButton, Rect, Sense, TextureHandle, TextureOptions, Vec2,
    output::IMEOutput, pos2, vec2,
};
use std::time::{Duration, Instant};

const WINDOWS: Pc = special(0xe05b);

#[derive(Default)]
pub struct View {
    texture: Option<TextureHandle>,
    /// Pointeur du serveur, dessiné par nous, et le point qui vise.
    pointer: Option<(TextureHandle, Vec2)>,
    shape: Pointer,
    /// Dernière taille demandée, et depuis quand elle est stable.
    size: Option<(u16, u16, u32)>,
    since: Option<Instant>,
    preedit: bool,
    /// Touches de modification et boutons enfoncés sur le serveur.
    held: Vec<Pc>,
    buttons: Vec<Button>,
    wheel: Vec2,
    rate: Rate,
}

/// Cadences, refaites chaque seconde à partir de compteurs qui ne font que monter.
#[derive(Default)]
struct Rate {
    since: Option<Instant>,
    frames: u64,
    bytes: u64,
    /// Images envoyées à l'écran depuis le début, et au dernier relevé.
    shown: u64,
    shown_before: u64,
    render: Duration,
    /// Images reçues, affichées et mégabits, par seconde.
    each: [f64; 3],
}

impl Rate {
    fn tick(&mut self, m: &Meter, now: Instant) {
        let Some(since) = self.since else {
            self.since = Some(now);
            (self.frames, self.bytes, self.shown_before) = (m.frames, m.bytes, self.shown);
            return;
        };
        let secs = now.duration_since(since).as_secs_f64();
        if secs < 1.0 {
            return;
        }
        // Une reconnexion remet les compteurs du bureau à zéro.
        let received = m.frames.saturating_sub(self.frames) as f64;
        let megabits = m.bytes.saturating_sub(self.bytes) as f64 * 8e-6;
        let shown = (self.shown - self.shown_before) as f64;
        self.each = [received / secs, shown / secs, megabits / secs];
        self.since = None;
        self.tick(m, now);
    }
}

fn color(p: u32) -> Color32 {
    let [_, r, g, b] = p.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// Taille d'une zone en pixels de l'écran, et zoom en pour cent.
pub fn pixels(size: Vec2, ppp: f32) -> (u16, u16, u32) {
    let n = |v: f32| (v * ppp).round() as u16;
    (n(size.x), n(size.y), (ppp * 100.0).round() as u32)
}

impl View {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        desktop: &dyn Desktop,
        active: bool,
        stats: bool,
    ) -> egui::Response {
        let ppp = ui.ctx().pixels_per_point();
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let started = Instant::now();
        let message = self.update(ui, desktop);
        self.rate.render = (self.rate.render * 7 + started.elapsed()) / 8;
        self.follow(ui, desktop, area.size(), ppp);

        let Some(texture) = &self.texture else {
            return response;
        };
        let remote = texture.resolution_vec2();
        let mut scale = (area.size() * ppp / remote).min_elem();
        // Un pixel pour un pixel dès que possible : c'est ce qui rend le texte net.
        if matches!(desktop.follows(), Follow::Pixels(_)) && (0.98..1.02).contains(&scale) {
            scale = 1.0;
        }
        let shown = remote * scale / ppp;
        let corner = area.min + (area.size() - shown) / 2.0;
        let corner = pos2(
            (corner.x * ppp).round() / ppp,
            (corner.y * ppp).round() / ppp,
        );
        let rect = Rect::from_min_size(corner, shown);
        ui.painter().rect_filled(area, 0.0, Color32::BLACK);
        egui::Image::new(texture).paint_at(ui, rect);
        if !message.is_empty() {
            ui.painter()
                .rect_filled(area, 0.0, Color32::from_black_alpha(140));
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                message,
                egui::FontId::proportional(18.0),
                Color32::WHITE,
            );
        }
        if stats && let Some(m) = desktop.meter() {
            self.stats(ui, area, &m, remote);
        }
        self.pointer(ui, &response, rect, scale / ppp);

        if active && ui.memory(|m| m.focused().is_none()) || response.is_pointer_button_down_on() {
            response.request_focus();
        } else if !active && response.has_focus() {
            response.surrender_focus();
        }
        if !response.has_focus() || !ui.input(|i| i.focused) {
            // Rien ne doit rester enfoncé là-bas pendant qu'on travaille ailleurs.
            self.release(desktop);
            return response;
        }
        let filter = EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
        ui.output_mut(|o| {
            o.ime = Some(IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect,
                cursor_rect: rect,
                should_interrupt_composition: false,
            });
        });
        for event in ui.input(|i| i.events.clone()) {
            self.event(desktop, &response, event, rect, remote);
        }
        let now = ui.input(|i| i.modifiers);
        self.hold(desktop, now, false);
        response
    }

    /// Reprend ce qui a changé dans l'image. Rend le message à afficher par-dessus.
    fn update(&mut self, ui: &egui::Ui, desktop: &dyn Desktop) -> String {
        let mut p = desktop.picture().lock().unwrap();
        if let Some(text) = p.copied.take() {
            ui.ctx().copy_text(text);
        }
        if p.pointer != self.shape {
            self.shape = p.pointer.clone();
            self.pointer = match &self.shape {
                Pointer::Image { size, hot, rgba } => {
                    let image = ColorImage::from_rgba_premultiplied(*size, rgba);
                    let hot = vec2(hot[0] as f32, hot[1] as f32);
                    let t = ui
                        .ctx()
                        .load_texture("pointeur", image, TextureOptions::LINEAR);
                    Some((t, hot))
                }
                _ => None,
            };
        }
        if let Some([left, top, right, bottom]) = p.dirty.take() {
            self.rate.shown += 1;
            let whole = self
                .texture
                .as_ref()
                .is_none_or(|t| t.resolution() != p.size);
            let [x, y, x2, y2] = if whole {
                [0, 0, p.size[0], p.size[1]]
            } else {
                [left, top, right, bottom]
            };
            let rows = p.pixels.chunks_exact(p.size[0].max(1)).skip(y).take(y2 - y);
            // Ligne par ligne : bien plus rapide qu'un `flat_map`, que le compilateur ne vectorise pas.
            let mut pixels = Vec::with_capacity((x2 - x) * (y2 - y));
            for row in rows {
                pixels.extend(row[x..x2].iter().copied().map(color));
            }
            let image = ColorImage::new([x2 - x, y2 - y], pixels);
            match &mut self.texture {
                Some(t) if whole => t.set(image, TextureOptions::LINEAR),
                Some(t) => t.set_partial([x, y], image, TextureOptions::LINEAR),
                None => {
                    let t = ui
                        .ctx()
                        .load_texture("bureau", image, TextureOptions::LINEAR);
                    self.texture = Some(t);
                }
            }
        }
        p.message.clone()
    }

    fn stats(&mut self, ui: &egui::Ui, area: Rect, m: &Meter, size: Vec2) {
        self.rate.tick(m, Instant::now());
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let ms = |d: Duration| format!("{:.1} ms", d.as_secs_f64() * 1e3).replace('.', ",");
        let maybe = |d: Option<Duration>| d.map_or("—".into(), ms);
        let [received, shown, rate] = self.rate.each;
        let lines = [
            ("Images reçues", format!("{received:.0} /s")),
            ("Images affichées", format!("{shown:.0} /s")),
            ("Débit", format!("{rate:.1} Mbit/s").replace('.', ",")),
            ("Aller-retour à l'ouverture", maybe(m.trip)),
            ("Clic ou frappe → image", maybe(m.reaction)),
            (
                "Codec",
                if m.codec.is_empty() { "—" } else { m.codec }.into(),
            ),
            ("Résolution", format!("{} × {}", size.x, size.y)),
            ("Décodage", ms(m.decode)),
            ("Préparation de l'affichage", ms(self.rate.render)),
        ];
        let (width, step) = (290.0, 17.0);
        let height = step * lines.len() as f32 + 14.0;
        let min = area.right_top() + vec2(-width - 12.0, 12.0);
        let card = Rect::from_min_size(min, vec2(width, height));
        let p = ui.painter();
        p.rect_filled(card, 8.0, Color32::from_black_alpha(235));
        let font = egui::FontId::proportional(12.0);
        for (i, (name, value)) in lines.iter().enumerate() {
            let y = card.top() + 7.0 + step * (i as f32 + 0.5);
            let (left, right) = (pos2(card.left() + 12.0, y), pos2(card.right() - 12.0, y));
            let gray = Color32::from_gray(185);
            p.text(left, egui::Align2::LEFT_CENTER, name, font.clone(), gray);
            p.text(
                right,
                egui::Align2::RIGHT_CENTER,
                value,
                font.clone(),
                Color32::WHITE,
            );
        }
    }

    /// Demande la taille de l'onglet, une fois la fenêtre stable.
    fn follow(&mut self, ui: &egui::Ui, desktop: &dyn Desktop, area: Vec2, ppp: f32) {
        let wanted = match desktop.follows() {
            Follow::No => return,
            Follow::Points => connexions::rdp::fit(pixels(area, 1.0)),
            Follow::Pixels(zoom) => {
                let (w, h, scale) = pixels(area, ppp);
                connexions::rdp::fit((w, h, if zoom == 0 { scale } else { zoom }))
            }
        };
        if self.size != Some(wanted) {
            self.size = Some(wanted);
            self.since = Some(Instant::now());
        }
        let Some(since) = self.since else { return };
        if since.elapsed() < Duration::from_millis(300) {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }
        self.since = None;
        let (w, h, scale) = wanted;
        if desktop.picture().lock().unwrap().size != [usize::from(w), usize::from(h)] {
            desktop.act(Act::Size(w, h, scale));
        }
    }

    fn pointer(&self, ui: &egui::Ui, response: &egui::Response, rect: Rect, scale: f32) {
        let Some(at) = response.hover_pos().filter(|p| rect.contains(*p)) else {
            return;
        };
        if self.shape == Pointer::Arrow {
            return;
        }
        ui.ctx().set_cursor_icon(CursorIcon::None);
        if let Some((t, hot)) = &self.pointer {
            let place = Rect::from_min_size(at - *hot * scale, t.resolution_vec2() * scale);
            egui::Image::new(t).paint_at(ui, place);
        }
    }

    /// Aligne les touches de modification du serveur sur `m` : relâche toujours, n'enfonce que si `press`.
    /// Une touche Maj seule n'y part donc jamais, et n'y déclenche ni « touches rémanentes » ni autre réglage.
    fn hold(&mut self, desktop: &dyn Desktop, m: Modifiers, press: bool) {
        for (on, key) in [
            (m.ctrl, CTRL),
            (m.shift, SHIFT),
            (m.alt, ALT),
            (m.mac_cmd, WINDOWS),
        ] {
            let at = self.held.iter().position(|h| *h == key);
            match (on, at) {
                (true, None) if press => {
                    self.held.push(key);
                    desktop.act(Act::Key(key, true));
                }
                (false, Some(i)) => {
                    self.held.remove(i);
                    desktop.act(Act::Key(key, false));
                }
                _ => {}
            }
        }
    }

    fn release(&mut self, desktop: &dyn Desktop) {
        self.hold(desktop, Modifiers::NONE, false);
        for b in std::mem::take(&mut self.buttons) {
            desktop.act(Act::Button(b, false));
        }
    }

    fn strike(&mut self, desktop: &dyn Desktop, m: Modifiers, key: Pc) {
        self.hold(desktop, m, true);
        desktop.act(Act::Key(key, true));
        desktop.act(Act::Key(key, false));
    }

    fn text(&mut self, desktop: &dyn Desktop, text: String) {
        self.hold(desktop, Modifiers::NONE, false);
        desktop.act(Act::Text(text));
    }

    fn event(
        &mut self,
        desktop: &dyn Desktop,
        response: &egui::Response,
        event: Event,
        rect: Rect,
        remote: Vec2,
    ) {
        let place = |p: egui::Pos2| {
            let p = (p - rect.min) / rect.size() * remote;
            let within = |v: f32, max: f32| v.clamp(0.0, max - 1.0) as u16;
            Act::Move(within(p.x, remote.x), within(p.y, remote.y))
        };
        let ctrl = |letter, code| {
            let letter = Some(letter);
            Pc { code, letter }
        };
        match event {
            Event::Text(t) => self.text(desktop, t),
            Event::Ime(ImeEvent::Preedit { text, .. }) => self.preedit = !text.is_empty(),
            Event::Ime(ImeEvent::Commit(t)) => {
                self.preedit = false;
                self.text(desktop, t);
            }
            Event::Copy => self.strike(desktop, Modifiers::CTRL, ctrl('c', 0x2e)),
            Event::Cut => self.strike(desktop, Modifiers::CTRL, ctrl('x', 0x2d)),
            Event::Paste(text) => {
                if desktop.wants_copies() {
                    desktop.act(Act::Copied(text));
                }
                self.strike(desktop, Modifiers::CTRL, ctrl('v', 0x2f));
            }
            Event::PasteImage(_) => self.strike(desktop, Modifiers::CTRL, ctrl('v', 0x2f)),
            Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } if !self.preedit => {
                if let Some((m, key)) = stroke(key, physical_key, modifiers) {
                    self.strike(desktop, m, key);
                }
            }
            Event::PointerMoved(p) if response.contains_pointer() || !self.buttons.is_empty() => {
                desktop.act(place(p));
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                let button = match button {
                    PointerButton::Primary => Button::Left,
                    PointerButton::Secondary => Button::Right,
                    PointerButton::Middle => Button::Middle,
                    _ => return,
                };
                if pressed && response.contains_pointer() && rect.contains(pos) {
                    // Maj ou Ctrl+clic étendent une sélection.
                    let m = Modifiers {
                        mac_cmd: false,
                        ctrl: modifiers.ctrl || modifiers.mac_cmd,
                        ..modifiers
                    };
                    self.hold(desktop, m, true);
                    desktop.act(place(pos));
                    desktop.act(Act::Button(button, true));
                    self.buttons.push(button);
                } else if !pressed && self.buttons.contains(&button) {
                    self.buttons.retain(|b| *b != button);
                    desktop.act(place(pos));
                    desktop.act(Act::Button(button, false));
                }
            }
            Event::MouseWheel { unit, delta, .. } if response.contains_pointer() => {
                let step = match unit {
                    MouseWheelUnit::Point => 3.0,
                    MouseWheelUnit::Line => 120.0,
                    MouseWheelUnit::Page => 360.0,
                };
                self.wheel += delta * step;
                let whole = vec2(self.wheel.x.trunc(), self.wheel.y.trunc());
                self.wheel -= whole;
                for (vertical, v) in [(true, whole.y), (false, whole.x)] {
                    if v != 0.0 {
                        let units = v as i16;
                        desktop.act(Act::Wheel { vertical, units });
                    }
                }
            }
            _ => {}
        }
    }
}

/// Touche à envoyer, avec ses touches de modification ; rien si elle s'écrit comme du texte.
fn stroke(key: Key, physical: Option<Key>, m: Modifiers) -> Option<(Modifiers, Pc)> {
    if let Some(code) = named(key) {
        return Some((m, special(code)));
    }
    if !m.ctrl && !m.mac_cmd {
        return None;
    }
    let code = position(physical.unwrap_or(key))?;
    let name = key.symbol_or_name();
    let letter = (name.chars().count() == 1).then(|| name.to_lowercase().chars().next().unwrap());
    let mut m = m;
    // ⌘ et une lettre d'un raccourci courant : Ctrl, comme on l'attend sous Windows et Linux.
    let usual = "abcfisuxyzvpo";
    if m.mac_cmd && letter.is_some_and(|l| usual.contains(l)) {
        m.mac_cmd = false;
        m.ctrl = true;
    }
    Some((m, Pc { code, letter }))
}

/// Touches sans caractère : code PC (jeu 1).
fn named(key: Key) -> Option<u16> {
    Some(match key {
        Key::Escape => 0x01,
        Key::Backspace => 0x0e,
        Key::Tab => 0x0f,
        Key::Enter => 0x1c,
        Key::F1 => 0x3b,
        Key::F2 => 0x3c,
        Key::F3 => 0x3d,
        Key::F4 => 0x3e,
        Key::F5 => 0x3f,
        Key::F6 => 0x40,
        Key::F7 => 0x41,
        Key::F8 => 0x42,
        Key::F9 => 0x43,
        Key::F10 => 0x44,
        Key::F11 => 0x57,
        Key::F12 => 0x58,
        Key::ArrowUp => 0xe048,
        Key::ArrowDown => 0xe050,
        Key::ArrowLeft => 0xe04b,
        Key::ArrowRight => 0xe04d,
        Key::Home => 0xe047,
        Key::End => 0xe04f,
        Key::PageUp => 0xe049,
        Key::PageDown => 0xe051,
        Key::Insert => 0xe052,
        Key::Delete => 0xe053,
        _ => return None,
    })
}

/// Raccourcis : position de la touche, lue par le serveur avec la disposition annoncée.
fn position(key: Key) -> Option<u16> {
    const ROWS: [(u16, &str); 4] = [
        (0x02, "1234567890"),
        (0x10, "QWERTYUIOP"),
        (0x1e, "ASDFGHJKL;"),
        (0x2c, "ZXCVBNM,./"),
    ];
    if key == Key::Space {
        return Some(0x39);
    }
    let name = key.symbol_or_name();
    ROWS.iter()
        .find_map(|(start, row)| Some(start + row.find(name)? as u16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake(Mutex<connexions::bureau::Picture>, Mutex<Vec<Act>>);
    impl Desktop for Fake {
        fn picture(&self) -> &Mutex<connexions::bureau::Picture> {
            &self.0
        }
        fn act(&self, act: Act) {
            self.1.lock().unwrap().push(act);
        }
        fn follows(&self) -> Follow {
            Follow::No
        }
        fn wants_copies(&self) -> bool {
            false
        }
    }

    #[test]
    fn rates_are_per_second_and_survive_a_reconnection() {
        let (mut r, t) = (Rate::default(), Instant::now());
        let meter = |frames, bytes| Meter {
            frames,
            bytes,
            ..Meter::default()
        };
        r.tick(&meter(10, 0), t);
        r.shown = 40;
        r.tick(&meter(60, 500_000), t + Duration::from_secs(2));
        assert_eq!(r.each, [25.0, 20.0, 2.0]);
        r.tick(&meter(3, 0), t + Duration::from_secs(3));
        assert_eq!(r.each, [0.0; 3]);
    }

    /// Coût d'une image entière à la finesse Retina : `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore = "mesure"]
    fn whole_picture_upload_time() {
        for size in [[1504, 910], [3008, 1822]] {
            let (ctx, d, mut v) = (egui::Context::default(), Fake::default(), View::default());
            d.0.lock().unwrap().resize(size[0], size[1]);
            let mut all = Vec::new();
            for _ in 0..40 {
                d.0.lock().unwrap().touch([0, 0, size[0], size[1]]);
                let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let t = Instant::now();
                    v.update(ui, &d);
                    all.push(t.elapsed());
                });
            }
            all.sort();
            println!("{size:?} : {:?} médian", all[all.len() / 2]);
        }
    }

    #[test]
    fn a_lone_modifier_is_never_sent_and_none_stays_down() {
        let (mut v, d) = (View::default(), Fake::default());
        v.hold(&d, Modifiers::SHIFT, false);
        assert!(d.1.lock().unwrap().is_empty());
        v.strike(&d, Modifiers::SHIFT, special(0xe04d));
        v.strike(&d, Modifiers::SHIFT, special(0xe04d));
        v.hold(&d, Modifiers::NONE, false);
        let key = |c, down| Act::Key(special(c), down);
        assert_eq!(
            *d.1.lock().unwrap(),
            [
                key(0x2a, true),
                key(0xe04d, true),
                key(0xe04d, false),
                key(0xe04d, true),
                key(0xe04d, false),
                key(0x2a, false)
            ]
        );
    }

    #[test]
    fn shortcuts_follow_the_position_and_plain_letters_stay_text() {
        // ⌘A sur un clavier français : la touche est à la place du Q américain.
        let cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        let (m, k) = stroke(Key::A, Some(Key::Q), cmd).unwrap();
        assert!(m.ctrl && !m.mac_cmd);
        assert_eq!((k.code, k.letter), (0x10, Some('a')));
        assert!(stroke(Key::E, None, cmd).unwrap().0.mac_cmd);
        assert!(stroke(Key::A, Some(Key::Q), Modifiers::SHIFT).is_none());
        assert_eq!(
            stroke(Key::F4, None, Modifiers::ALT).unwrap().1,
            special(0x3e)
        );
    }
}
