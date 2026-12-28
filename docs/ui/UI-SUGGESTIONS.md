# Rigscope: UI redesign proposal

A plan for a richer Rigscope in the spirit of classic Windows system-information tools: a category tree, dense property tables, gauges, icons, gradient colours, a layered background, and cards that rearrange when the window changes size. The design is original: it takes the ideas of such tools, not anyone's icons, artwork or layout.

![Overview at 1920x1040, dark](images/mockup-1920.png)

| 1200x720, dark | 1200x720, Sensors, light | 900x600 |
|---|---|---|
| ![Overview at 1200x720](images/mockup-1200.png) | ![Sensors at 1200x720 in the light theme](images/mockup-1200-sensors-light.png) | ![Overview at 900x600](images/mockup-900.png) |

**Live mockups:** [app.html](mockups/app.html) reflows with the browser window and has switches for theme, background, motion, a running test, loading and an alert. [motion.html](mockups/motion.html) plays each effect on its own. Download them and open them in a browser: GitHub shows only their source. They are HTML, so they show the look and the timing, not egui's own text rendering. Sample data only.

**What it is based on.** Version 0.1.0 on a Windows 11 laptop with real data, 0.1.1 with sample data, and the 0.1.1 source (`crates/rigscope/src`), which every file and function name here refers to. Faults in the app as it is today are in [CRITIQUE.md](CRITIQUE.md); this file does not repeat them, and its P1 fixes come first (section 10).

**Limits that stay.** egui and eframe 0.38.1 on wgpu, both themes, full keyboard use, the 900x600 minimum window, and an idle cost no higher than 0.1.1's [1.6 % of one core](../windows/0.1.1-test.md).

Code blocks are sketches. Their egui calls and icon names were checked against the source of the crate versions in `Cargo.lock`, but **none of the code was compiled**.

Contents: 1 Direction · 2 Redesign list · 3 Colours · 4 Type, spacing, depth · 5 Gauges, scopes and marks · 6 Icons · 7 Cards and responsive layout · 8 Motion · 9 Background · 10 Order of work

---

## 1. Direction: a bench instrument

Rigscope is well built: one component set, honest empty and error states, status as an icon plus a word, both themes. But it reads as a plain web dashboard. One cyan accent does every job, live values are bare text, and every surface is one flat fill.

The app mark is an oscilloscope trace. Make that the idea of the whole interface:

- **Scope screens.** Every chart and sparkline sits on a recessed dark screen with a fine grid and a glowing trace, in the light theme too. This is the one thing people should remember.
- **Gauges with a scale.** An arc with tick marks, like a meter, so 12 % and 100 % differ at a glance.
- **A colour per kind of hardware.** Processor blue, graphics pink, memory orange, storage teal, the rest slate. A gradient means identity. Flat green, amber or red means status. The two never mix.
- **Lettering like test equipment.** Condensed sans for labels, small letter-spaced capitals for groups, monospace only for figures.
- **Depth in layers.** Background, card, recessed screen or track, popup.
- **Short motion.** Things move because something happened, for at most 200 ms.

---

## 2. Redesign list

**P1** changes the first impression, **P2** completes it, **P3** is polish.

### P1

**1. One category tree with gradient icon tiles.** Merge the sidebar and the section list of Hardware, Software and System into one 248 px tree. This gives about 190 px back to the content on those pages.

- Page rows: a 22 px tile in the domain gradient with a white icon, the name, a right-aligned count. Child rows: a 14 px icon in the domain colour. A thin vertical line joins the children.
- Above the tree: logo, computer name, operating system. The title bar already says "Rigscope".
- One branch is open at a time: the one that holds the current page, or the one the user opened last. `tree_open: Option<Page>` on `App` is enough; it need not be saved.
- Settings stays pinned below the tree. Show a normal scrollbar when the tree is longer than the window, so that no page is hidden without a sign.
- While the Hardware, Software or System filter has text, the tree must keep what the section list does today: the hit count per section, and sections without hits faded.
- When another computer is open (`app.viewing`), the tree still means this PC. Keep Audit selected, show "Audit > SAMPLE-04" as the title, and use the inner section list for that computer ([P2-6](CRITIQUE.md#p2-6-another-computers-inventory-looks-like-this-pcs)).
- *Where:* `App::sidebar` and `nav_item`; `inventory::side_item` for the rows; `inventory::show` skips `Panel::left("sections")` when the tree is shown.
- *Keyboard:* Up and Down move focus as egui does already. Right opens a branch, Left closes it. egui moves focus on Left and Right too, so the focused row must claim them: `ui.memory_mut(|m| m.set_focus_lock_filter(id, EventFilter { horizontal_arrows: true, ..Default::default() }))`. Ctrl+1 to Ctrl+9 stay. Announce the open state with the row's name ("Hardware, expanded").

**2. Gauges for live values.** The four Overview tiles become gauge cards: CPU load, CPU temperature with a red tick at the limit, GPU load (caption: its temperature and power), Memory in use (caption: "24.9 of 64 GiB"). Each has a scope sparkline of the last 60 s. A click opens Sensors. On Sensors, each pinned sensor becomes a tile with a gauge and "min · max". Fans, clocks, power and voltages have no natural scale: give them a number tile with a sparkline and no arc. *Where:* new `widgets::gauge` (section 5); `overview::tiles`, `sensors::pinned_charts`, `stress::stat_tiles`, `gpu::stats`.

**3. A colour per domain** (section 3). It also fixes a fault: `pinned_charts` colours by position (`series[i % 6]`), so CPU load is orange in its chart and cyan in its row, and unpinning one sensor recolours the others. A second sensor of the same domain in one chart is dashed, a third dotted (`Shape::dashed_line`, `Shape::dotted_line`).

**4. Set numbers and units properly.** Value and unit are one monospace string today, which leaves a hole in "58  %". Draw the number in Plex Mono, then a 3 px gap, then the unit in the condensed face at 62 % of the size, muted. *Where:* `reading_parts(kind, value, fahrenheit) -> (String, &'static str)` beside `reading` in `app.rs`; `widgets::value(ui, number, unit, size)` with one baseline and one accessible name.

**5. Density.**

| Item | Now | Proposed | Where |
|---|---|---|---|
| Page title, card heading | 24, 16 | 22, 15 | `theme::TITLE`, `SECTION` |
| Body, caption | 14.5, 12.5 | 14, 12 | `theme::BODY`, `CAPTION` |
| Table and property row | 30 to 31 | 28 | `table::ROW`, `widgets::definitions` |
| Sensor row | 30 | 26 | `sensors::rows` |
| Sidebar row | 31 | 32 page, 25 child | `App::sidebar` |

Property tables: a faint fill on every second row, no lines, key column 132 to 200 px and at most 40 % of the card. Remove `ui.set_min_height(ui.available_height())` in `table::definitions`, so that a short section ends after its last row.

**6. Three honest states that look different.**

- *Loading:* grey bars with a passing highlight, and the words 0.1.1 already has ("Reading sensors…"). New `widgets::skeleton`.
- *Not available:* a lock, one sentence ("Needs administrator: Windows hides this sensor."), one button ("Restart as admin"). Slate, not amber: it is a limit, not a fault. New `widgets::unavailable(ui, why, action)`, for `overview::tiles`, `stress::temperature_limit` and `drives::target`. In `temperature_limit` it replaces the "Stop at" field when the part has no sensor.
- *Warning and critical:* the arc turns flat amber or red, and a chip with an icon and a word appears ("High", "Critical").

**7. Hot and full must look hot and full.** One function, `tone_of(reading, &settings.alerts) -> Tone`, for the gauge, the sensor row, the attention strip and the drive rows. Thresholds come from the alert rules, as `overview::drive_limit` already does for drives. Critical at the threshold; for temperatures, a warning from 5 °C below it; volumes amber at the threshold and red from 95 %. Load never warns: 100 % CPU is busy, not broken.

**8. The running test, everywhere.** `App::running_strip` shows "5:12 of 15:00", what is being tested, and a 3 px progress line along its bottom edge. Its name opens the test's page, and Stop asks once ([P1-4](CRITIQUE.md#p1-4-long-tests-no-time-left-and-one-click-throws-the-work-away)). Try it with "Run a test" in [app.html](mockups/app.html).

**9. Responsive cards** (section 7), **the P1 motion** (section 8) and **the background** (section 9).

### P2

**10. Status bar.** 28 px along the bottom: a dot, the sensor count and interval, the alert state; on the right "Demo data", the user's rights (a button that calls `restart_as_admin` for a standard user) and the version. It replaces the pill in `sidebar` and the "Demo data" pill in `header`. `Panel::bottom("status").exact_size(28.0)`, shown before the left panel so that it spans the window.

**11. Match the Windows title bar.** It is neutral grey above a blue-black app: a visible seam. Windows 11 lets an app colour it. `App::apply_theme` is the wrong place: it has no window handle and does not run when Windows itself changes theme. Call this from `App::ui(ui, frame)` whenever `ui.visuals().dark_mode` differs from the last value. It needs the feature `Win32_Graphics_Dwm` on `windows-sys`, and `raw-window-handle = "0.6"` as a direct dependency (already in `Cargo.lock`).

```rust
// platform.rs. Windows 10 returns an error for these attributes, which is ignored.
#[cfg(windows)]
pub fn tint_title_bar(frame: &eframe::Frame, fill: Color32, text: Color32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR};
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(w) = handle.as_raw() else { return };
    for (what, c) in [(DWMWA_CAPTION_COLOR, fill), (DWMWA_TEXT_COLOR, text)] {
        let bgr = u32::from_le_bytes([c.r(), c.g(), c.b(), 0]);
        // SAFETY: the window outlives this call, and `bgr` is the 4-byte COLORREF it asks for.
        unsafe { DwmSetWindowAttribute(w.hwnd.get() as _, what as u32, std::ptr::from_ref(&bgr).cast(), 4) };
    }
}
```

**12. Overview content.**

- *Attention strip* under the header, only when something needs it: "2 things need attention", the items, "Review". Built from `tone_of` and the drive health words.
- *This computer:* the striped property table, a tile per row, one drive per line, a chevron that opens the matching section, the serial number masked (item 16).
- *Storage:* `health` and `volumes` in one card. Per drive: name, temperature, chip, and the reason indented under that drive. Per volume: "688 GB free of 1.86 TB" and a bar.
- *Last benchmark results:* name, value, a rank bar, "3rd of 18".

**13. Sensors table.** Groups are cards. Row: a domain-coloured square, name, value, a **range bar**, min, max, pin. The range bar shows the span from min to max on the sensor's scale, with a marker at the current value; it replaces the sparkline and the Average column, which move to the tooltip. The CPU threads become one row with a strip of small bars; a chevron lists them. A pinned row has a filled accent pin on a raised square, so the state is not told by colour alone; the tooltip names the action. The time range is a segmented control in the header.

**14. Charts.** `charts::scale` gets a minimum span per kind (20 °C, 20 %, 10 % of the value for clocks, power and voltage): today a 1 °C change draws a cliff. Each line ends in its value and a short name ("56 CPU"), pushed 13 px apart when they collide. This replaces the legend.

**15. Benchmarks.** First use: one card with what the 51 tests cover, the expected time and "Run all", instead of 51 dashes and 16 boxes that say "Not run". "Run group" becomes a real `Kind::Secondary` button, and each result gets a rank bar beside "7th".

**16. Mask serial numbers.** Show the last four characters, with an eye button to reveal. Copy and export use the full value; say so in the tooltip. *Where:* `overview::computer`, `table::definitions`, a switch in `settings::general`.

**17. Test pages before a run.** Fill the empty side with live gauges of the parts that will be loaded, and the last result. The GPU preview shows a dimmed still of the chosen scene in place of a black slab.

**18. Alerts that are noticed.** An unread count on the Alerts row, cleared when the page is opened, and the fired list above the rules ([P2-2](CRITIQUE.md#p2-2-alerts-what-fired-is-hard-to-find-afterwards)). The pencil sits right after the rule's name.

### P3

19. **Drive scan map** (`drives::square`): readable blocks in a quiet teal, so that amber and red blocks stand out.
20. **Empty states** (`compare::pickers`, `fleet::show`): a labelled "Choose file" button; "Export" blocked with a reason (`button_if`).
21. **Empty and zero values** (`table::value`): a blank cell is a muted dash; 0 problem devices is a green check.
22. **Blocked buttons** (`button_if`): a lock before the label when the reason is administrator rights.

---

## 3. Colours

### 3.1 Palette

Add to `Pal`: `alt` (every second property row), `soft` (row separators), `track` (the empty part of gauges and bars), `faint` (units, counts, group labels), `good_fill`, `warn_fill` and `bad_fill` (arcs and bars). `series` stays for anything that is not hardware.

| Token | Dark | Light |
|---|---|---|
| nav, bg | `0B0F13`, `0F1418` | `E8ECEF`, `F3F5F7` |
| surface (cards) | `151B21` | `FFFFFF` |
| alt | `1A222A` | `F5F7F9` |
| raised | `1F2932` | `D8E0E6` |
| line, soft | `28333D`, `1E2730` | `D3DAE0`, `E7ECF0` |
| track | `1F2932` | `E9EEF1` |
| bar (as today; outlines) | `5F707B` | `7F8E98` |
| text | `E7ECEF` | `14202A` |
| muted | `9BA9B3` | `52616B` |
| faint | `7C8B96` | `5A6973` |
| accent, on_accent | `38BDD6`, `06171B` | `0A7C93`, `FFFFFF` |
| good, warn, bad | `4FBF7B`, `E5B03C`, `F0655F` | `1B7A43`, `8A5A00`, `C3352F` |
| good_fill, warn_fill, bad_fill | as above | `288F51`, `B87400`, `D9453E` |

**Scope screens use one set in both themes:** screen `0B1116`, edge `1E2932` (dark theme) or `33424D` (light), grid `8DEBF7` at 9 %, labels `9BA9B3`, figures `E7ECEF`.

Contrast on a card: text 14.6:1 dark and 16.5:1 light, muted 7.2:1 and 6.4:1, faint 5.0:1 and 5.7:1. Two rules follow from the numbers:

- `faint` drops to 4.2:1 on `raised` in the dark theme, so counts in a selected row use `muted`.
- `track` alone is too weak to show where a bar ends (1.3:1), so bars get a 1 px outline in `bar` (3.4:1), and gauges their ticks.

### 3.2 Domains and gradients

| Domain | deep | base | glow | tile end |
|---|---|---|---|---|
| Processor | `1B5FD1` | `338CED` | `6CC8FF` | `2F86EA` |
| Graphics | `A91E63` | `C93A78` | `FF8FBF` | `D4447F` |
| Memory | `B04A0C` | `E27A2C` | `FFB36B` | `D4691C` |
| Storage | `0A6F5D` | `16B494` | `74E8C8` | `0F957D` |
| Other | `4E5C67` | `8C9AA5` | `C3CED6` | `6F7E89` |
| Accent | `0E7F97` | `38BDD6` | `8DEBF7` | `1291AB` |

| Use | Gradient | Lowest contrast |
|---|---|---|
| Icon tile, both themes | `deep` to `tile end`, top left to bottom right, white icon | 3.6:1 (an icon needs 3:1) |
| Arc and bar, dark | `base` to `glow` | 3.6:1 on a card |
| Arc and bar, light | `deep` to `tile end` | 3.6:1 on a card, 3.1:1 on the track |
| Trace on a scope screen | flat `glow`, over a fill of `glow` at 28 % fading to 0 | 9:1 |
| Primary button, dark | `1FA6C2` to `5AD6EA`, text `06171B` | 6.4:1 |
| Primary button, light | `086A7E` to `0A7C93`, text white | 4.9:1 |
| Status arcs and bars | never a gradient | 3.2:1 |

Cards that hold numbers stay flat. Gradients belong to marks, buttons, the background, and cards without figures (first run, empty states).

Colour is never the only cue. To someone with red-green colour blindness, graphics pink and storage teal look almost the same in the light theme, and close in the dark one. That is why tiles carry an icon, traces end in a name, and warnings carry an icon and a word. Warning and good chips use a 12 % tint in the light theme; an accent chip must stay at 5 % for its text to reach 4.5:1.

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain { Cpu, Gpu, Memory, Storage, Other, Accent }

pub struct Stops { pub deep: Color32, pub base: Color32, pub glow: Color32, pub tile: Color32 }

impl Domain {
    pub fn stops(self) -> &'static Stops { /* the table above, as constants */ }

    /// Start and end of an arc or a bar.
    pub fn arc(self, dark: bool) -> [Color32; 2] {
        let s = self.stops();
        if dark { [s.base, s.glow] } else { [s.deep, s.tile] }
    }

    /// From a sensor id ("cpu/temp/package") or a section id ("hardware/smart").
    pub fn of(id: &str) -> Domain {
        let id = id.strip_prefix("hardware/").unwrap_or(id);
        match id.split('/').next().unwrap_or("") {
            "cpu" => Domain::Cpu,
            "gpu" | "displays" => Domain::Gpu,
            "memory" => Domain::Memory,
            "disk" | "volume" | "storage" | "smart" | "smart-attributes" | "volumes" | "volume-use" => Domain::Storage,
            _ => Domain::Other,
        }
    }
}
```

### 3.3 Drawing a gradient

For straight-edged pieces, egui has `Shape::gradient_rect(rect, Direction::LeftToRight, [from, to])`. For a rounded tile or button:

```rust
/// `angle` in degrees, clockwise: 0 runs left to right, 90 top to bottom, 45 top left to bottom right.
/// (CSS counts from another zero: its 135deg is 45 here.)
pub fn gradient_rect(p: &egui::Painter, rect: Rect, radius: f32, from: Color32, to: Color32, angle: f32) {
    // A mesh has no smoothed edge. This rectangle has one; the mesh covers all but its rim.
    p.rect_filled(rect, radius, from.lerp_to_gamma(to, 0.5));
    let dir = Vec2::angled(angle.to_radians());
    let half = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()) / 2.0;
    let color = |q: Pos2| {
        from.lerp_to_gamma(to, ((q - rect.center()).dot(dir) / half * 0.5 + 0.5).clamp(0.0, 1.0))
    };
    let r = (radius - 1.0).min(rect.size().min_elem() / 2.0 - 1.0).max(0.0);
    let inner = rect.shrink(1.0 + r);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center()));
    for (c, start) in [(inner.right_bottom(), 0.0), (inner.left_bottom(), 90.0),
                       (inner.left_top(), 180.0), (inner.right_top(), 270.0)] {
        for i in 0..=6 {
            let a = (start + 15.0 * i as f32).to_radians();
            let q = c + r * vec2(a.cos(), a.sin());
            mesh.colored_vertex(q, color(q));
        }
    }
    let n = mesh.vertices.len() as u32 - 1;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(egui::Shape::mesh(mesh));
}
```

eframe dithers by default (`NativeOptions::dithering`), which keeps soft gradients free of visible bands.

---

## 4. Type, spacing, depth

Keep the three bundled fonts.

| Role | Font | Size |
|---|---|---|
| Page title, card heading | Plex Sans Condensed SemiBold | 22, 15 |
| Body, buttons, tree pages | Regular | 14 |
| Tables, tree children | Regular | 13.5 |
| Caption, chips (SemiBold) | Regular | 12 |
| Group label | SemiBold capitals, `RichText::extra_letter_spacing(0.9)` | 11 |
| Figure in a gauge; in a wide gauge card | Plex Mono Medium | 22; 27 |
| Figure in a table | Plex Mono Medium | 12.5 to 13 |
| Unit | Plex Sans Condensed | 62 % of its figure, at least 11 |

Figures compared in a column are monospace and right-aligned. Names and units never are.

- **Spacing:** card gap 12; page margin 20, or 16 with the icon rail; card padding 16 by 14, gauge cards 14 by 12.
- **Radius:** card 12, strip 10, screen, control and tile 8, chip 6, bar 4.
- **Heights:** header 60 (48 when the window is under 660 high), tree page 32, tree child 25, control 32, chip 20, status bar 28.
- **Card:** flat `surface`, 1 px `line` border, a 1 px lit line along the top (white at 5 % in dark), and a shadow through `Frame::shadow`: `Shadow { offset: [0, 8], blur: 22, spread: 0, color: black at 34 % }` in dark, `[0, 4]`, blur 14, `14202A` at 8 % in light. Popups and toasts keep the deepest shadow.

---

## 5. Gauges, scopes and marks

**Gauge.** An arc of 270° that opens at the bottom, one eleventh of the size thick, with round ends. Inside it, scale ticks every 10 % (1 px, `bar`), with longer ones at each quarter (1.5 px, `muted`). Then the figure and its unit. A 2 px red tick across the arc marks a limit. Sizes: 84; 104 in wide gauge cards; 80 in sensor tiles; 64 in the dock and the pop-out, without ticks, which would touch the figure. Scales: load 0 to 100 %, temperature 20 to 100 °C.

```rust
/// `fraction` and `limit` are 0..=1 along the scale. `colors`: `Domain::arc`, or a status fill twice.
/// The caller draws the figure. `name`: "CPU temperature: 56 °C, limit 95 °C".
pub fn gauge(ui: &mut Ui, size: f32, fraction: f32, colors: [Color32; 2], limit: Option<f32>, name: &str) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, name));
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let (c, paint) = (rect.center(), ui.painter());
    let width = (size / 11.0).round().max(5.0);
    let radius = size / 2.0 - width / 2.0 - 3.0;
    let at = |t: f32, rad: f32| c + rad * Vec2::angled((135.0 + 270.0 * t).to_radians());
    let arc = |to: f32| -> Vec<Pos2> {
        let n = (to * 48.0).ceil().max(1.0) as usize;
        (0..=n).map(|i| at(to * i as f32 / n as f32, radius)).collect()
    };
    let cap = |t: f32, color: Color32| paint.circle_filled(at(t, radius), width / 2.0, color);

    paint.line(arc(1.0), Stroke::new(width, p.track));
    cap(0.0, p.track);
    cap(1.0, p.track);
    if size >= 72.0 {
        let inner = radius - width / 2.0 - 2.0;
        for i in (0..=20).filter(|i| i % 2 == 0 || i % 5 == 0) {
            let (len, stroke) = if i % 5 == 0 { (5.0, Stroke::new(1.5, p.muted)) } else { (3.0, Stroke::new(1.0, p.bar)) };
            let t = i as f32 / 20.0;
            paint.line_segment([at(t, inner), at(t, inner - len)], stroke);
        }
    }
    let to = fraction.clamp(0.0, 1.0);
    if to > 0.0 {
        let [from, end] = colors;
        paint.line(arc(to), Stroke::new(width * 2.2, from.gamma_multiply(0.18))); // halo
        paint.line(arc(to), egui::epaint::PathStroke::new_uv(width, move |_, q| {
            let a = (q - c).angle().to_degrees(); // 0 = right, 90 = down
            from.lerp_to_gamma(end, ((a - 135.0).rem_euclid(360.0) / 270.0).clamp(0.0, 1.0))
        }));
        cap(0.0, from);
        cap(to, from.lerp_to_gamma(end, to));
    }
    if let Some(l) = limit {
        let half = width / 2.0 + 2.0;
        paint.line_segment([at(l, radius - half), at(l, radius + half)], Stroke::new(2.0, p.bad_fill));
    }
    r
}
```

**Scope screen.** One function, `charts::screen(painter, rect, columns, rows)`: the screen fill, its 1 px edge, the grid. `line_chart` and `sparkline` draw on it. The trace is drawn twice: 6 px wide at 16 %, then 1.75 px solid. Sparklines are 44 px high; load is always drawn on 0 to 100.

**Bars.** Volume bar 8 px, rank bar 7 px, range bar 4 px with a 3 px marker. Radius 4, `track`, the outline of 3.1, a gradient fill or a flat status fill.

---

## 6. Icons

Phosphor Regular through `egui_phosphor`, which the app already uses (`use egui_phosphor::regular as icon;`). All names below exist in 0.15.0. No new crate and no second set.

A page tile is `gradient_rect(p, rect, 8.0, s.deep, s.tile, 45.0)` and the glyph in white at 60 % of the tile's size, centred: 22 px in the tree, 28 px on card headings. A child or inline icon is the glyph alone at 14 px, in `base` (dark) or `deep` (light).

| Page | Icon | Domain |
|---|---|---|
| Overview | `SQUARES_FOUR` | Accent |
| Hardware | `CPU` | Processor |
| Software | `PACKAGE` | Other |
| System | `DESKTOP_TOWER` | Other |
| Sensors | `THERMOMETER` | Accent |
| Benchmarks | `GAUGE` | Accent |
| GPU test | `GRAPHICS_CARD` | Graphics |
| Stability | `PULSE` | Processor |
| Drive scan | `HARD_DRIVE` | Storage |
| Monitor test | `MONITOR` | Graphics |
| Compare, Audit, Alerts, Settings | `GIT_DIFF`, `LIST_CHECKS`, `BELL`, `GEAR` | Other |

| Section or card | Icon |
|---|---|
| `hardware/cpu`, `gpu`, `displays`, `memory` | `CPU`, `GRAPHICS_CARD`, `MONITOR`, `MEMORY` |
| `hardware/board`, `slots`, `pci`, `usb` | `CIRCUITRY`, `CIRCUITRY`, `PLUGS_CONNECTED`, `USB` |
| `hardware/storage`, `volumes`, `volume-use` | `HARD_DRIVE`, `DATABASE`, `DATABASE` |
| `hardware/smart`, `smart-attributes` | `SHIELD_CHECK` |
| `hardware/audio`, `input`, `printers`, `battery` | `SPEAKER_HIGH`, `KEYBOARD`, `PRINTER`, `BATTERY_HIGH` |
| `hardware/problems` | `WARNING`, amber above 0 |
| `software/programs`, `updates`, `startup`, `tasks`, `licenses` | `PACKAGE`, `ARROWS_CLOCKWISE`, `PLAY`, `LIST_CHECKS`, `KEY` |
| `system/os`, `uptime`, `access`, `processes` | `DESKTOP_TOWER`, `HOURGLASS_MEDIUM`, `LOCK`, `PULSE` |
| `system/services`, `service-state`, `drivers`, `events` | `GEAR`, `GEAR`, `CIRCUITRY`, `WARNING` |
| `system/users`, `sessions`, `groups`, `shares` | `USERS`, `USER`, `USERS_THREE`, `FOLDER_OPEN` |
| `system/environment`, `power` | `TERMINAL_WINDOW`, `POWER` |
| `system/network-adapters`, `network-addresses`, `routes`, `connections` | `NETWORK` |
| `system/security`, `security-products` | `SHIELD_CHECK` |
| Sensor groups: temperatures, load, clocks, voltages, power, fans | `THERMOMETER`, `GAUGE`, `WAVE_SINE`, `WAVE_SINE`, `LIGHTNING`, `FAN` |
| Chips: good, warning, critical, not available | `CHECK_CIRCLE`, `WARNING`, `X_CIRCLE`, `LOCK` |
| Pin, reveal, copy | `PUSH_PIN_SIMPLE`, `EYE`, `COPY` |

Every icon-only button keeps its accessible name and a tooltip. In the icon rail each page needs both.

---

## 7. Cards and responsive layout

All sizes are egui points, so Windows scaling is already accounted for. Two independent rules decide the layout.

**1. The frame, by window width.**

| Window | Sidebar | Right side |
|---|---|---|
| under 1160 | 56 px icon rail; Hardware, Software and System keep today's inner section list | |
| 1160 to 2199 | 248 px tree | |
| 2200 to 2999 | 264 px tree | 320 px dock: the pinned gauges, on every page |
| 3000 and wider | 264 px tree | 640 px dock, two gauges across |

The step is 1160, not 1200, because the default 1200 px window can come out a few points narrower at 125 % or 150 % scaling. Today's `narrow` test in `App::show` is `< 900.0`, which the minimum window never reaches, so the icon rail will be on screen for the first time: check it as a new feature.

**2. The cards, by the content width `C`** (what is left inside the page margins).

| Class | `C` | Typical window |
|---|---|---|
| Narrow | under 860 | 900 to 947 |
| Regular | 860 to 1399 | 948 to 1687: 1200x720, 1280x680, 1536x816 |
| Wide | 1400 and more | 1688 and wider: 1920x1040 |

A 12-column grid with 12 px gaps, at most 2560 wide:

| Card | Narrow | Regular | Wide |
|---|---|---|---|
| Gauge card, 4 across | gauge and sparkline | adds "min · max" | gauge 104; min, average and max as figures |
| This computer | 12 | 7 | 5 |
| Storage | 12, drives beside volumes | 5, stacked | 3, stacked |
| Benchmark results | 12, two columns, no "3rd of 18" | 12, two columns | 4, one column |
| History charts | only on Sensors, stacked | only on Sensors, 6 + 6 | 6 + 6, also on Overview, where they fill the height that is left |
| Pinned sensor tiles | up to 6 across | up to 6 across | up to 8 across |
| Sensor groups | 1 column | 2 columns | 3 columns |

Pinned tiles share the row equally, at most 280 wide. Each sensor group goes into the shortest column. Inside a card, names end in "…" with the full text on hover, and figures are never cut: the caption goes first, then the sparkline.

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Class { Narrow, Regular, Wide }

pub fn class(content: f32) -> Class {
    if content < 860.0 { Class::Narrow } else if content < 1400.0 { Class::Regular } else { Class::Wide }
}

/// One row of cards. `spans` are parts of 12.
pub fn row(origin: Pos2, width: f32, height: f32, spans: &[u8]) -> Vec<Rect> {
    const GAP: f32 = 12.0;
    let unit = (width - GAP * 11.0) / 12.0;
    let mut x = origin.x;
    spans.iter().map(|&s| {
        let w = unit * f32::from(s) + GAP * f32::from(s - 1);
        let r = Rect::from_min_size(pos2(x, origin.y), vec2(w, height));
        x += w + GAP;
        r
    }).collect()
}

// Overview, below the gauges. The same three cards in every class, so none can go missing.
let (width, layout) = (ui.available_width(), class(ui.available_width()));
let rows: &[&[u8]] = match layout {
    Class::Narrow => &[&[12], &[12], &[12]],
    Class::Regular => &[&[7, 5], &[12]],
    Class::Wide => &[&[5, 3, 4]],
};
let mut cards = [summary_card(app), storage_card(app), results_card(app)].into_iter();
for spans in rows {
    let group: Vec<_> = cards.by_ref().take(spans.len()).collect();
    let height = group.iter().map(|c| c.height(layout)).fold(0.0, f32::max); // from its row count
    let rects = row(ui.cursor().min, width, height, spans);
    for (card, rect) in group.iter().zip(&rects) {
        let shown = glide(ui, card.id, *rect, layout as u8 + 4 * u8::from(tree_shown)); // section 8
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(shown));
        card.draw(app, &mut child);
    }
    ui.advance_cursor_after_rect(rects[0].union(rects[rects.len() - 1]));
}
```

Known row heights are what makes the glide possible. They replace `ui.columns(..)` in `overview::show` and `sensors::pinned_charts`.

**What the first screen of Overview shows**

| Window | Frame, class | Visible without scrolling |
|---|---|---|
| 900x600 | rail, Narrow | strip, four gauge cards, nine rows of "This computer" |
| 1200x720 | tree, Regular | strip, gauge cards, "This computer" beside "Storage", the head of the results |
| 1536x816 | tree, Regular | the same, and the first three rows of results |
| 1920x1040 | tree, Wide | everything, with two history charts filling the last row |
| 2560x1300 | tree and dock, Wide | the same, with the pinned gauges at the right |

**The other pages**

| Page | Narrow | Regular and Wide |
|---|---|---|
| Hardware, Software, System | rail and inner section list; the filter on its own line | tree; property cards at most 900 wide; on Wide a section with more than 16 rows splits into two columns |
| Sensors | six small tiles, charts stacked | see the card table |
| Benchmarks | list 300, detail right | list 380; on Wide "Where it fits" beside the result |
| GPU test, Stability | controls stay at the left (272, as today) with the Start button in a pinned footer; the result first at the right | controls 312; on Wide the figures in a third column |
| Drive scan | target card, then the map | map at most 1400 wide |
| Monitor test | thumbnails as many as fit at 190 | at most 8 across |
| Compare | pickers stacked | pickers side by side, list at most 1200 |
| Audit | filter on its own line; Computer, Problems, Live first | all columns |
| Alerts | fired alerts above the rules; a rule takes two lines | one line per rule; on Wide the two lists side by side |
| Settings | one column, at most 720 | two columns on Wide |

In every table the name column gets the spare width before any other column ([P1-3](CRITIQUE.md#p1-3-tables-the-name-is-cut-first-even-while-filtering-by-name)). The header, the running strip and the status bar are always pinned; only the page body scrolls.

**Pop-out sensor window** (`sensors::popout`), by its own width: under 360 today's list; 360 to 519 gauge tiles two across; from 520 three across.

---

## 8. Motion

The effects take their ideas from the component library 21st.dev and from common practice. The timings are this proposal's own, within the limits in [P2-8](CRITIQUE.md#p2-8-motion-and-backgrounds-limits-to-agree-before-the-redesign) of the critique.

### 8.1 Rules

1. **An event starts it, 200 ms end it.** egui redraws the whole window for each animated frame, so afterwards no more frames are asked for. A sensor poll is not such an event: new readings snap.
2. **Two loops are allowed,** both signs of work going on, both at 10 frames a second: the refresh arrow while the hardware is read, and the highlight on loading bars.
3. **Nothing moves while a test runs** (`app.heavy`), while the window is minimised, covered or not focused, when Windows "Animation effects" is off, or while screenshots are taken. The running strip updates with the repaint the app already asks for every 500 ms.
4. **egui's `animation_time` is the one switch.** At 0 egui's own hover effects stop, and so do the helpers below. The screenshot run and the UI tests already set it to 0.
5. **Measure.** Idle CPU on Overview, visible and focused, stays at or below 1.6 % of one core.

```rust
// app.rs. `motion_was` starts as true, so that a test which has set animation_time to 0 keeps it.
fn motion(&self, ctx: &egui::Context) -> bool {
    self.settings.animations
        && self.system_animations // read at start, and again when the window gets focus
        && self.heavy.is_none()
        && self.shots.is_none()
        && ctx.input(|i| {
            let v = i.viewport();
            v.minimized != Some(true) && v.occluded != Some(true) && v.focused != Some(false)
        })
}
// In App::show, once a frame:
let on = self.motion(ui.ctx());
if on != self.motion_was {
    ui.ctx().all_styles_mut(|s| s.animation_time = if on { 0.12 } else { 0.0 });
    self.motion_was = on;
}

// platform.rs; the feature Win32_UI_WindowsAndMessaging is already on. Elsewhere: return true.
#[cfg(windows)]
pub fn system_animations() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on: i32 = 1;
    // SAFETY: `on` is a BOOL for the call to write into.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, std::ptr::from_mut(&mut on).cast(), 0) };
    on != 0
}

// widgets.rs
/// 0 to 1, eased, over the `secs` after `start` (in egui's time). Asks for frames only until it gets there.
pub fn progress_since(ctx: &egui::Context, start: f64, secs: f32) -> f32 {
    if ctx.global_style().animation_time == 0.0 {
        return 1.0;
    }
    let t = ((ctx.input(|i| i.time) - start) as f32 / secs).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(t)
}

#[derive(Clone, Copy)]
struct Glide { class: u8, from: Pos2, shown: Pos2, start: f64, pass: u64 }

/// Where to draw a card now. It moves only when the layout class changes while it is on screen.
pub fn glide(ui: &Ui, id: Id, target: Rect, class: u8) -> Rect {
    let ctx = ui.ctx();
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let mut g = ctx
        .data(|d| d.get_temp::<Glide>(id))
        .filter(|g| pass - g.pass <= 1) // not drawn last time: another page was open, so do not glide
        .unwrap_or(Glide { class, from: target.min, shown: target.min, start: f64::NEG_INFINITY, pass });
    if g.class != class {
        g = Glide { class, from: g.shown, start: now, ..g };
    }
    g.shown = g.from + (target.min - g.from) * progress_since(ctx, g.start, 0.2);
    g.pass = pass;
    ctx.data_mut(|d| d.insert_temp(id, g));
    Rect::from_min_size(g.shown, target.size())
}
```

### 8.2 Effects

[motion.html](mockups/motion.html) shows each of them.

| Effect | What the user sees | Time | egui | |
|---|---|---|---|---|
| Cards glide on resize | when a resize changes the class or the sidebar, cards glide to their new places; sizes change at once; within one class cards simply follow the edge | 200 ms | `glide` | P1 |
| Selection slides (`widgets::segmented`) | the highlight moves to the new item and takes its width | 160 ms | `animate_value_with_time` for the left edge and for the width | P1 |
| Tree opens and closes | children slide open under a clip, the caret turns | 180 ms | `animate_bool_with_time_and_easing(id, open, 0.18, cubic_out)` gives `t`; allocate `height * t` and clip; `CARET_DOWN` above 0.5 | P1 |
| Reading again | the arrow turns until the read ends ([P2-5](CRITIQUE.md#p2-5-refresh-nothing-happens-on-screen-and-failure-is-silent)), then "Read just now" | loop, 10 fps | rotate the glyph by time; `request_repaint_after(100 ms)` while `inventory_job` is set | P1 |
| Running test | time, progress line, Stop | no motion | item 8 | P1 |
| Opening a page | the page fades in and rises 6 px; gauges run up from 0, figures with them | 180, 200 ms | store the time of the page change; `ui.set_opacity(t)`; `fraction * progress_since(..)` | P2 |
| Loading, then cards | a highlight passes over grey bars; then each card fades in, 20 ms after the one before | loop, 10 fps; 200 ms in all | a `Shape::gradient_rect` band moved by time; `set_opacity` on the card's `Ui` | P2 |
| New benchmark result | the figure counts up and its rank bar grows, after the run has ended | 200 ms | `progress_since` | P2 |
| Hover, only on cards that open something | the card rises 2 px, the shadow deepens, the border takes the domain colour | 120 ms | `ctx.animate_bool(id, hovered)` | P2 |
| Toast | slides in 24 px, slides out; its time bar steps with the repaint each second that toasts already ask for | 200, 120 ms | `Toast::at` exists | P2 |
| A reading turns into a warning | the row takes the warning tint, and keeps it | 200 ms | `ctx.animate_bool(id, warn)` | P2 |
| Counting on every poll | figures and arcs move to each new reading | 200 ms | off by default; offer it only if rule 5 still holds | P3 |

Focus rings are never animated or hidden, and a control can be used from the first frame of its animation.

**Left out on purpose:** moving backgrounds, glows that follow the pointer, highlights running along a test's progress bar, pulsing dots, flashing rows, blur and glass. They need frames without end, compete with the readings, or need a render pass that egui does not have.

---

## 9. Background

Cards are opaque, so the background shows in the header, between the cards and below short pages. It never moves.

| Layer | Dark | Light |
|---|---|---|
| 1. Base | `bg` | `bg` |
| 2. Colour field, top left, in the page's own domain colour (Overview: processor) | `base` at 18 % | `deep` at 9 % |
| 3. Colour fields, top right (graphics) and bottom (storage) | `base` at 26 % | `deep` at 14 % |
| 4. Glow behind the title | accent at 8 % | accent at 5 % |
| 5. Scope grid: lines every 48 px, a dot at each crossing, fading out downwards; it starts to the right of the title | `8DEBF7` at 5.5 %, dots 16 % | `0A7C93` at 8 %, dots 20 % |
| 6. Circuit pattern in the bottom right corner: straight tracks with 45° bends, round pads, a small chip | `9BA9B3` at 18 % | `52616B` at 20 % |
| 7. The trace of the app mark, in the header between the title and the first button | accent: 6 px at 12 %, 1.5 px at 50 % | the same |

The page's own colour in layer 2 makes each page recognisable at the edge of one's view, and the trace ties the header to the logo.

**Text on it.** Only the page title and its context line may sit on the background, at the left, where the grid is absent. Measured in the mockup, the title has at least 10.7:1 and the muted line 4.9:1, in both themes. Everything else gets a card or an opaque control. Accent-coloured links and `faint` text never sit on it. An icon-only button may: it keeps 3.1:1 over the brightest grid dot.

**Setting "Background":** *Full*, *Grid only* (1, 5), *Plain* (1). Plain is also used while a test runs, for screenshots, and on the GPU test and Monitor test pages, where nothing may tint the picture. When the window loses focus the background stays: it is a finished mesh, and it costs nothing while no frame is drawn.

**In egui.** One mesh for layers 2 to 6, without textures. Build it when the size, theme, page or setting changes, keep it as an `Arc<Mesh>`, and paint the same one in every frame.

```rust
/// A soft field of colour: full in the middle, nothing at the rim.
fn field(m: &mut Mesh, at: Pos2, reach: Vec2, color: Color32) {
    let first = m.vertices.len() as u32;
    m.colored_vertex(at, color);
    for i in 0..48u32 {
        m.colored_vertex(at + Vec2::angled(i as f32 / 48.0 * std::f32::consts::TAU) * reach, Color32::TRANSPARENT);
        m.add_triangle(first, first + 1 + i, first + 1 + (i + 1) % 48);
    }
}

/// A straight line whose colour may change along it: grid lines, circuit tracks.
fn seg(m: &mut Mesh, a: Pos2, b: Pos2, width: f32, from: Color32, to: Color32) {
    let n = (b - a).normalized().rot90() * (width / 2.0);
    let i = m.vertices.len() as u32;
    for (q, c) in [(a + n, from), (a - n, from), (b - n, to), (b + n, to)] {
        m.colored_vertex(q, c);
    }
    m.add_triangle(i, i + 1, i + 2);
    m.add_triangle(i, i + 2, i + 3);
}

fn backdrop(r: Rect, page: Domain, dark: bool) -> Mesh {
    let mut m = Mesh::default();
    let tint = |d: Domain, a: f32| (if dark { d.stops().base } else { d.stops().deep }).gamma_multiply(a);
    let (near, far, glow) = if dark { (0.18, 0.26, 0.08) } else { (0.09, 0.14, 0.05) };
    let long = r.size().max_elem();
    let reach = Vec2::splat(long * 0.45);
    field(&mut m, r.left_top() + vec2(0.07, -0.03) * long, reach, tint(page, near));
    field(&mut m, r.right_top() + vec2(0.01, -0.01) * long, reach, tint(Domain::Gpu, far));
    field(&mut m, pos2(r.left() + r.width() * 0.6, r.bottom() + 0.11 * long), reach, tint(Domain::Storage, far));
    field(&mut m, pos2(r.left() + r.width() * 0.28, r.top() - 80.0), vec2(770.0, 180.0), tint(Domain::Accent, glow));
    // then the grid with `seg` and `Mesh::add_colored_rect` for the dots, and the circuit with `seg`
    m
}

// App::show, after the left and bottom panels and before the central one:
let r = ui.available_rect_before_wrap();
let paint = ui.painter().with_clip_rect(r);
paint.rect_filled(r, 0.0, p.bg);
paint.add(egui::Shape::Mesh(self.backdrop.clone())); // the kept Arc<Mesh>
```

The central panel must then stop painting over it: remove `.fill(p.bg)` in `App::show`, and in the inner panels of `benchmarks.rs`, `gpu.rs`, `inventory.rs` and `stress.rs`. Snap grid lines to whole pixels. Draw layer 7 in `App::header` with `painter.line`, which smooths its edges.

---

## 10. Order of work

**First the critique's P1 fixes.** They are faults in 0.1.1 that a new look would only cover up, and the redesign builds on them. In the order [CRITIQUE.md](CRITIQUE.md#suggested-order) suggests:

1. [P2-7](CRITIQUE.md#p2-7-the-screenshot-run-hides-the-riskiest-states), small: the screenshot run must show the real states at 900x600. Every later step is checked with it.
2. [P1-1](CRITIQUE.md#p1-1-gpu-test-the-start-button-is-off-screen): the GPU test's Start button in a pinned footer, the verdict first.
3. [P1-2](CRITIQUE.md#p1-2-audit-the-filter-disappears-and-the-status-columns-are-out-of-view) and [P1-3](CRITIQUE.md#p1-3-tables-the-name-is-cut-first-even-while-filtering-by-name): filters that stay visible, and names that get the width.
4. [P1-4](CRITIQUE.md#p1-4-long-tests-no-time-left-and-one-click-throws-the-work-away) and [P2-5](CRITIQUE.md#p2-5-refresh-nothing-happens-on-screen-and-failure-is-silent): time left, a question before a test is thrown away, a visible refresh.

**Then the redesign,** each step a change that can ship by itself:

5. Tokens: the new `Pal` fields, `Domain`, `gradient_rect`, `widgets::value`, density (items 3 to 5). Every page improves at once.
6. Marks: gauge, scope screen, bars, `tone_of`, the three states (items 2, 6, 7).
7. The tree and the icon rail (item 1).
8. The card grid with Overview, then Sensors, then the other pages (item 9, section 7).
9. Background (section 9).
10. Motion: the switch and the P1 effects.
11. The rest of P2, then P3.

**Check after each step.** Render every page with `rigscope --demo --screenshot all PATH`, `--size` 900x600, 1200x720, 1536x816 and 1920x1040, in both `--theme`s. After steps 8, 9 and 10 also measure idle CPU the way the [0.1.1 test](../windows/0.1.1-test.md) did, and run the CPU benchmarks once with the window visible: the scores should match 0.1.1's.
