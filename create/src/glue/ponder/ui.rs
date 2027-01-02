//! Draws Ponder's screen around its scenes (`PonderUI`, `NavigatableSimiScreen`) with Create's own icons.

use super::{Page, draw::scene, shortcut};
use crate::glue::lang::{translated, translated_with};
use crate::glue::settings_screen::streak_shape;
use crate::glue::{items, keys};
use crate::platform::client::hud_layout::{Blend, PoseOp};
use crate::platform::{
    ClientHost, DrawContext, GuiBlitRegion, GuiCanvas, GuiDrawError, GuiVertex, Identifier,
    ItemStack, SceneParticle, Text,
};
use create_engine::gauge::mix_colors;
use create_engine::ponder::Point;
use create_engine::ponder::program::{Button as Click, Input, Pointing, Step, Text as Says, Words};
use create_engine::ponder::screen::{
    Button, HOVER, Mark, Shade, Speech, bar_at, speech_box, words_alone, words_at,
};
use create_engine::ponder::view::View;
use std::f32::consts::FRAC_PI_2;

const ICONS: &str = "create:gui/icons";
const WIDGETS: &str = "create:gui/widgets";
/// Ponder's row of Create's `icons.png`.
const ROW: f32 = 144.0;
const DISABLE: [f32; 2] = [128.0, 160.0];

const SEE_THROUGH: u32 = 0xDD00_0000;
const FLAT: u32 = 0xFF00_0000;
const TEXT: u32 = 0xFFEE_EEEE;
const DARKER: u32 = 0xFFA3_A3A3;
const WARM: Shade = [0x40FF_EEDD, 0x20FF_EEDD];
const WINDOW: Shade = [0x607A_6000, 0x207A_6000];
const STREAK: u32 = 0xFF10_1010;
const NAV: u32 = 0xAA_9999;
const FLASH: u32 = 0xC6_FFC9;
const BAR: [u32; 2] = [0x80AA_AADD, 0x50AA_AADD];

const TITLE_WIDTH: i32 = 180;
const LINE: i32 = 9;
/// What is fainter isn't there.
const FAINT: f32 = 1.0 / 16.0;

type Drawn = Result<(), GuiDrawError>;
type Canvas<'a> = dyn GuiCanvas + 'a;

/// A frame of the screen.
struct Frame<'a> {
    host: &'a dyn ClientHost,
    page: &'a Page,
    w: f32,
    h: f32,
    /// How far between two ticks of the screen's controls.
    partial: f32,
    under: Option<Button>,
}

pub(super) fn draw(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    page: &Page,
    sparks: Vec<Vec<SceneParticle>>,
) {
    let screen = &page.screen;
    let [w, h] = page.size;
    let f = Frame {
        host,
        page,
        w,
        h,
        partial: screen.partial(page.partial),
        under: page.button_under(),
    };
    let zoom = match page.transition.at(page.partial) {
        t if t > 0.0 => 1.0 - 0.5 * (1.0 - t.abs()),
        t => 1.0 + 0.5 * (1.0 - t.abs()),
    };
    let about = [
        PoseOp::Translate(w / 2.0, h / 2.0),
        PoseOp::Scale(zoom, zoom),
        PoseOp::Translate(-w / 2.0, -h / 2.0),
    ];
    let zoomed = |draw: &mut dyn DrawContext, part: &dyn Fn(&mut Canvas) -> Drawn| {
        let all = draw.draw_gui(&mut |c| c.scope(&about, None, &mut |c| part(c)));
        if let Err(e) = all {
            page.complain(&format!("{e:?}"));
        }
    };
    items::gadget_gui::dim(host, draw);
    zoomed(draw, &|c| f.back_arrows(c));
    let scenes = [Some(screen.index), screen.other(page.partial)];
    for (i, sparks) in sparks.into_iter().enumerate() {
        if !scenes.contains(&Some(i)) {
            continue;
        }
        let view = page.view(i);
        zoomed(draw, &|c| f.platform(c, i, &view, false));
        scene(draw, page, i, &view, zoom, sparks);
        zoomed(draw, &|c| f.platform(c, i, &view, true));
    }
    zoomed(draw, &|c| {
        f.information(c)?;
        if !screen.identify {
            for i in scenes.into_iter().flatten() {
                f.windows(c, i)?;
            }
        }
        f.next_up(c)?;
        for (x, width, end) in [(20.0, 20.0, 0x20), (90.0, 70.0, 0x10)] {
            let colors = [0x40 << 24 | NAV, end << 24 | NAV];
            for side in [1.0, -1.0] {
                let at = [w / 2.0 - side * x, h - 51.0];
                breadcrumb(c, at, side * width, side * 5.0, colors)?;
            }
        }
        f.tips(c)?;
        f.bar(c)?;
        Button::ALL.into_iter().try_for_each(|b| f.button(c, b))
    });
    if screen.identify && f.under.is_none() && page.mouse[1] < h - 80.0 {
        f.identified(draw);
    }
}

// ---------------------------------------------------------------------------------------------
// Shapes

fn faded(argb: u32, by: f32) -> u32 {
    let alpha = ((argb >> 24) as f32 * by.clamp(0.0, 1.0)) as u32;
    alpha << 24 | (argb & 0xFF_FFFF)
}

/// `Color.scaleAlphaForText`: text that is all but clear would be drawn whole.
fn faded_text(argb: u32, by: f32) -> u32 {
    (faded(argb, by) >> 24).max(5) << 24 | (argb & 0xFF_FFFF)
}

fn text(c: &mut Canvas, text: &str, at: [f32; 2], argb: u32, shadow: bool) -> Drawn {
    c.text(&Text::literal(text), at, argb, shadow)
}

/// A column of colours, each place its height and colour.
fn column(c: &mut Canvas, [x, y, w, h]: [f32; 4], [top, bottom]: Shade) -> Drawn {
    c.fill_gradient([x, y, w, h], top, bottom)
}

/// `BoxElement`: its background and border lie around `rect`.
fn framed(c: &mut Canvas, [x, y, w, h]: [f32; 4], ground: u32, border: Shade) -> Drawn {
    let [x, y, w, h] = [x - 3.0, y - 3.0, w + 6.0, h + 6.0];
    c.fill([x, y - 1.0, w, 1.0], ground)?;
    c.fill([x, y + h, w, 1.0], ground)?;
    c.fill([x - 1.0, y, w + 2.0, h], ground)?;
    c.fill([x, y, w, 1.0], border[0])?;
    c.fill([x, y + h - 1.0, w, 1.0], border[1])?;
    column(c, [x, y + 1.0, 1.0, h - 2.0], border)?;
    column(c, [x + w - 1.0, y + 1.0, 1.0, h - 2.0], border)
}

fn sprite(
    c: &mut Canvas,
    texture: &str,
    uv: [f32; 2],
    at: [f32; 2],
    size: i32,
    argb: u32,
) -> Drawn {
    let region = GuiBlitRegion {
        uv,
        src: [size; 2],
        tex: [256; 2],
    };
    let size = size as f32;
    c.blit(
        texture,
        [at[0], at[1], size, size],
        region,
        argb,
        Blend::Textured,
    )
}

fn icon(c: &mut Canvas, uv: [f32; 2], at: [f32; 2]) -> Drawn {
    sprite(c, ICONS, uv, at, 16, u32::MAX)
}

fn scaled(
    c: &mut Canvas,
    at: [f32; 2],
    scale: f32,
    part: &mut dyn FnMut(&mut Canvas) -> Drawn,
) -> Drawn {
    let pose = [PoseOp::Translate(at[0], at[1]), PoseOp::Scale(scale, scale)];
    c.scope(&pose, None, &mut |c| part(c))
}

fn item(c: &mut Canvas, stack: &ItemStack, at: [f32; 2], scale: f32) -> Drawn {
    scaled(c, at, scale, &mut |c| c.item(stack, [0.0; 2], 0))
}

/// `UIRenderHelper.breadcrumbArrow`: pointing left, or right where its width is below 0.
fn breadcrumb(
    c: &mut Canvas,
    [x, y]: [f32; 2],
    width: f32,
    indent: f32,
    [from, to]: Shade,
) -> Drawn {
    const HEIGHT: f32 = 20.0;
    let all = width.abs() + 2.0 * indent.abs();
    let mix = |at: f32| mix_colors(from, to, at / all);
    let colors = [from, mix(indent.abs()), mix(indent.abs() + width.abs()), to];
    let columns = [0.0, indent, width, indent + width];
    let at = |column: usize, down: f32| GuiVertex {
        pos: [x - indent + columns[column], y + down * HEIGHT],
        argb: colors[column],
    };
    c.triangles(&[
        [at(0, 0.5), at(1, 0.0), at(1, 1.0)],
        [at(1, 1.0), at(1, 0.0), at(2, 0.0)],
        [at(1, 1.0), at(2, 0.0), at(2, 1.0)],
        [at(2, 0.5), at(2, 0.0), at(3, 0.0)],
        [at(2, 0.5), at(3, 1.0), at(2, 1.0)],
    ])
}

/// `PonderUI.renderSpeechBox`: its corner, where what it holds goes.
fn speech(
    c: &mut Canvas,
    [x, y]: [f32; 2],
    pointing: Pointing,
    size: [i32; 2],
    border: Shade,
) -> Result<[f32; 2], GuiDrawError> {
    let Speech {
        at,
        arrow,
        quarters,
        arrow_color,
    } = speech_box(pointing, size, border);
    let corner = [x + at[0] as f32, y + at[1] as f32];
    let [w, h] = size.map(|v| v as f32);
    framed(c, [corner[0], corner[1], w, h], FLAT, border)?;
    let pose = [
        PoseOp::Translate(x + arrow[0] as f32 + 4.0, y + arrow[1] as f32 + 4.0),
        PoseOp::Rotate(f32::from(quarters) * FRAC_PI_2),
    ];
    c.scope(&pose, None, &mut |c| {
        sprite(c, WIDGETS, [0.0, 24.0], [-4.0; 2], 8, u32::MAX)?;
        sprite(c, WIDGETS, [8.0, 24.0], [-4.0; 2], 8, arrow_color)
    })?;
    Ok(corner)
}

// ---------------------------------------------------------------------------------------------
// The screen's parts, from the back to the front

impl Frame<'_> {
    fn says(&self, key: &str) -> String {
        translated(self.host, &format!("ponder.ui.{key}"))
    }

    fn width(&self, text: &str) -> i32 {
        self.host.text_width(&Text::literal(text))
    }

    fn lines(&self, text: &str, width: i32) -> Vec<Text> {
        self.host.text_split(&Text::literal(text), width)
    }

    fn centred(
        &self,
        c: &mut Canvas,
        line: &str,
        [x, y]: [f32; 2],
        argb: u32,
        shadow: bool,
    ) -> Drawn {
        let x = x - (self.width(line) / 2) as f32;
        text(c, line, [x, y], argb, shadow)
    }

    fn back_arrows(&self, c: &mut Canvas) -> Drawn {
        let x = (-9.0 + 30.0 * self.page.back_arrow.at(self.page.partial)).trunc();
        let colors = [0x80 << 24 | NAV, 0x30 << 24 | NAV];
        let at = Button::Back.at(self.page.screen_size())[0] as f32;
        let mut arrow = |x, width| breadcrumb(c, [x, self.h - 51.0], width, 5.0, colors);
        if x + 30.0 < at {
            arrow(x + 30.0, at + 20.0 - (x + 30.0))?;
        }
        arrow(x, 30.0)?;
        arrow(x - 30.0, 30.0)
    }

    /// The shadow under a scene's plate, or the flash around it as the scene is over.
    fn platform(&self, c: &mut Canvas, i: usize, view: &View, flash: bool) -> Drawn {
        let program = self.page.screen.scenes[i].program();
        let [x, z, size] = program.plate.map(f64::from);
        let partial = self.page.screen.scene_partial(self.page.partial);
        let (edge, far, colors) = if flash {
            let alpha = self.page.screen.flash.at(partial) * 0.9;
            let wave = 1.0 - (alpha * alpha * 2.0 - 1.0).powi(2);
            if wave <= 0.0 {
                return Ok(());
            }
            let color = faded(0xAA << 24 | FLASH, alpha);
            (1.0 / 1024.0, 0.5 + f64::from(wave) * 0.75, [color, FLASH])
        } else {
            (0.0, -4.0, [0x6600_0000, 0])
        };
        let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let [front, back] = view.line([0.0; 2]);
        for side in 0..4 {
            let (a, b) = (corners[side], corners[(side + 1) % 4]);
            // Straight out of the side.
            let out = [b[1] - a[1], a[0] - b[0]];
            let toward = out[0] * (front[0] - back[0]) + out[1] * (front[2] - back[2]);
            if toward <= 0.0 {
                continue;
            }
            let at = |of: [f64; 2], y: f64, argb: u32| {
                let at: Point = [
                    x + of[0] * size + out[0] * edge,
                    y,
                    z + of[1] * size + out[1] * edge,
                ];
                let pos = view.screen(at).map(|v| v as f32);
                GuiVertex { pos, argb }
            };
            let (top, low) = (
                [at(a, 0.0, colors[0]), at(b, 0.0, colors[0])],
                [at(a, far, colors[1]), at(b, far, colors[1])],
            );
            c.triangles(&[[top[0], top[1], low[0]], [low[0], top[1], low[1]]])?;
        }
        Ok(())
    }

    /// The item, and the title of the scene, which turns over to the next one's.
    fn information(&self, c: &mut Canvas) -> Drawn {
        let screen = &self.page.screen;
        let fade = screen.fade.at(self.partial);
        let diff = screen.lazy.at(self.partial) - screen.index as f32;
        let away = diff.abs();
        let alone = screen.scenes.len() == 1 || away < 0.01;
        let other = match alone {
            true => screen.index,
            false => screen.index.saturating_add_signed(diff.signum() as isize),
        };
        let Some(other) = self.page.titles.get(other) else {
            return Ok(());
        };
        let titles = [&self.page.titles[screen.index], other];
        let [lines, others] = titles.map(|t| self.lines(t, TITLE_WIDTH));
        let between = |a: f32, b: f32| (a + (b - a) * away).trunc();
        let [tall, wide] = [
            [&lines, &others].map(|l| (LINE as usize * l.len()) as f32),
            titles.map(|t| self.width(t).min(TITLE_WIDTH) as f32),
        ];
        let height = 26.0 + between(tall[0], tall[1]);
        let length = ((70.0 + between(wide[0], wide[1])) * fade).trunc();
        let middle = [55.0, 19.0 + (height / 2.0).floor()];
        c.triangles(&streak_shape(middle, height, length, STREAK))?;
        c.triangles(&streak_shape(
            middle,
            height,
            -(30.0 * fade).trunc(),
            STREAK,
        ))?;
        framed(c, [21.0, 21.0, 30.0, 30.0], FLAT, WARM)?;
        item(c, &self.page.stack, [20.0, 20.0], 2.0)?;
        text(c, &self.says("pondering"), [59.0, 25.0], DARKER, false)?;
        let title = |c: &mut Canvas, lines: &[Text], y: f32, by: f32| {
            for (i, line) in lines.iter().enumerate() {
                let y = y + (LINE as usize * i) as f32;
                c.text(line, [0.0, y], faded_text(TEXT, by), false)?;
            }
            Ok(())
        };
        if alone {
            let at = [PoseOp::Translate(59.0, 39.0)];
            return c.scope(&at, None, &mut |c| title(c, &lines, 0.0, fade));
        }
        let turned = [
            (&others, diff * -90.0 + diff.signum() * 90.0, away),
            (&lines, diff * -90.0, 1.0 - away),
        ];
        for (lines, degrees, by) in turned {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let pose = [
                PoseOp::Translate(59.0, 45.0 + 5.0 * sin),
                PoseOp::Scale(1.0, cos),
            ];
            c.scope(&pose, None, &mut |c| title(c, lines, -6.0, by))?;
        }
        Ok(())
    }

    /// The texts and the presses a scene shows.
    fn windows(&self, c: &mut Canvas, i: usize) -> Drawn {
        let stage = &self.page.screen.scenes[i];
        let partial = self.page.screen.scene_partial(self.page.partial);
        let view = self.page.view(i);
        let camera = &stage.camera;
        let still = camera.value.last == camera.value.now && camera.value.now == camera.target;
        for window in &stage.windows {
            let fade = window.fade.at(partial);
            if fade < FAINT {
                continue;
            }
            match &stage.program().steps[window.step] {
                Step::Text(says) => {
                    let at = says.at.map(|p| view.screen(p).map(|v| v as f32));
                    self.words(c, &stage.program().id, says, at, still, fade)?;
                }
                Step::Input(input) => {
                    let at = view.screen(input.at).map(|v| v as f32);
                    self.press(c, input, at, fade)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// `TextWindowElement.render`.
    fn words(
        &self,
        c: &mut Canvas,
        scene: &str,
        says: &Says,
        point: Option<[f32; 2]>,
        still: bool,
        fade: f32,
    ) -> Drawn {
        let key = match &says.words {
            Words::Own(n) => format!("create.ponder.{scene}.text_{n}"),
            Words::Shared(key) => format!("create.ponder.shared.{key}"),
        };
        let size = [self.w, self.h];
        let about = point.unwrap_or_else(|| words_alone(size));
        let at = words_at(size, about, says.near, still);
        let lines = self.lines(&translated(self.host, &key), at.width);
        let widths = lines.iter().map(|l| self.host.text_width(l));
        let wide = widths.max().unwrap_or(0) as f32;
        let tall = (LINE * lines.len() as i32 - 1) as f32;
        framed(c, [at.x - 10.0, at.y + 3.0, wide, tall], FLAT, WINDOW)?;
        let color = mix_colors(0xFF00_0000 | says.color.rgb(), 0xFFFF_FFDD, 0.5);
        if let Some([x, _]) = point {
            let long = (at.x - x) * fade;
            let (x, long) = (x + long.min(0.0), long.abs());
            c.fill([x, at.y, long, 1.0], color)?;
            column(c, [x, at.y + 1.0, long, 1.0], [0xFF49_4949, 0xFF39_3939])?;
        }
        for (i, line) in lines.iter().enumerate() {
            let at = [(at.x - 10.0).trunc(), at.y + (3 + LINE * i as i32) as f32];
            c.text(line, at, faded_text(color, fade), false)?;
        }
        Ok(())
    }

    /// `InputWindowElement.render`.
    fn press(&self, c: &mut Canvas, input: &Input, [x, y]: [f32; 2], fade: f32) -> Drawn {
        let slide = 10.0 * (1.0 - fade);
        let [x, y] = match input.pointing {
            Pointing::Right => [x - slide, y],
            Pointing::Left => [x + slide, y],
            Pointing::Down => [x, y - slide],
            Pointing::Up => [x, y + slide],
        };
        let held = input.held.as_ref();
        let held = held.map(|k| translated(self.host, &format!("ponder.ponder.shared.{k}")));
        let key = held.as_ref().map_or(0, |k| self.width(k));
        let stack = input.item.as_ref().and_then(|id| {
            let id = Identifier::parse(id).ok()?;
            Some(ItemStack::of(self.host.item_key(&id)?))
        });
        let squares = i32::from(input.button.is_some()) + i32::from(stack.is_some());
        let size = [key + 24 * squares, 24 * squares.min(1)];
        let [x, y] = speech(c, [x, y], input.pointing, size, WARM)?;
        if let Some(held) = held {
            let down = ((size[1] - LINE) as f32 / 2.0 + 2.0).trunc();
            text(c, &held, [x + 2.0, y + down], faded(TEXT, fade), false)?;
        }
        let mut x = x + key as f32;
        if let Some(button) = input.button {
            let u = match button {
                Click::Left => 208.0,
                Click::Scroll => 224.0,
                Click::Right => 240.0,
            };
            scaled(c, [x, y], 1.5, &mut |c| icon(c, [u, 32.0], [0.0; 2]))?;
            x += 24.0;
        }
        stack.map_or(Ok(()), |stack| item(c, &stack, [x, y], 1.5))
    }

    fn next_up(&self, c: &mut Canvas) -> Drawn {
        let screen = &self.page.screen;
        let up = screen.next_up;
        let next = self.page.titles.get(screen.index + 1);
        let Some(title) = next.filter(|_| screen.scene().finished && up.value.now > FAINT) else {
            return Ok(());
        };
        let [x, y] = Button::Right.at(self.page.screen_size());
        let at = [x as f32 + 10.0, y as f32 - 6.0 + up.at(self.partial) * 5.0];
        let says = self.says("next_up");
        let wide = self.width(title).max(self.width(&says)) + 5;
        let border = match self.under {
            Some(Button::Right) => HOVER,
            _ => WARM,
        };
        speech(c, at, Pointing::Down, [wide, 20], border)?;
        self.centred(c, &says, [at[0], at[1] - 29.0], DARKER, true)?;
        self.centred(c, title, [at[0], at[1] - 19.0], TEXT, true)
    }

    /// What the button under the mouse does.
    fn tips(&self, c: &mut Canvas) -> Drawn {
        let Some(button) = self.under else {
            return Ok(());
        };
        let screen = &self.page.screen;
        let last = screen.scenes.len() - 1;
        let key = match button {
            Button::Left if screen.index == 0 => return Ok(()),
            Button::Right if screen.index == last => return Ok(()),
            Button::Identify => "identify",
            Button::Left => "previous",
            Button::Close => "close",
            Button::Right => "next",
            Button::Replay => "replay",
            Button::Slow => "slow_text",
            Button::Back if super::PAGES.with_borrow(|p| p.len() > 1) => "think_back",
            Button::Back => "exit",
        };
        let middle = if button == Button::Slow { 5 } else { 10 };
        let x = button.at(self.page.screen_size())[0] + middle;
        let at = [x as f32, self.h - 16.0];
        self.centred(c, &self.says(key), at, DARKER, button != Button::Back)
    }

    fn bar(&self, c: &mut Canvas) -> Drawn {
        let screen = &self.page.screen;
        let stage = screen.scene();
        let [x, y, w] = bar_at(self.page.screen_size()).map(|v| v as f32);
        framed(c, [x, y, w, 1.0], FLAT, WARM)?;
        let (x, y) = (x - 2.0, y - 2.0);
        let full = (w + 4.0) * screen.progress.at(self.partial);
        c.fill([x, y + 1.0, full, 2.0], BAR[0])?;
        c.fill([x, y + 3.0, full, 1.0], BAR[1])?;
        let under = self.page.mark();
        let mut key = |mark: Mark, at: f32| {
            let time = screen.time_of(mark);
            let selected = under == Some(mark);
            let (alpha, tall) = if selected { (0xE0, 8.0) } else { (0x70, 4.0) };
            let color = alpha << 24 | 0xFF_FFFF;
            if selected {
                c.fill([x + at, y + 9.0, 2.0, tall], color)?;
                let (sign, off) = match stage.time < time {
                    true => (">", -2.0 - self.width(">") as f32),
                    false => ("<", 4.0),
                };
                let mut style = crate::platform::text::TextStyle::default();
                style.bold = Some(true);
                let sign = Text::literal(sign).with_style(style);
                c.text(&sign, [x + at + off, y + 10.0], color, false)?;
            }
            c.fill([x + at, y, 2.0, 1.0 + tall], color)
        };
        match under {
            Some(mark @ Mark::Start) => key(mark, 0.0)?,
            Some(mark @ Mark::End) => key(mark, w + 4.0)?,
            _ => {}
        }
        for (i, time) in stage.keyframes.iter().enumerate() {
            let at = *time as f32 / stage.total as f32 * (w + 2.0);
            key(Mark::Key(i), at.trunc())?;
        }
        Ok(())
    }

    fn button(&self, c: &mut Canvas, button: Button) -> Drawn {
        let screen = &self.page.screen;
        let fade = match button {
            Button::Back => 1.0,
            _ => screen.button_fade(button, self.partial),
        };
        if fade < 0.1 {
            return Ok(());
        }
        let [x, y] = button.at(self.page.screen_size()).map(|v| v as f32);
        let border = screen.shade(button, self.partial).map(|v| faded(v, fade));
        let ground = match button {
            Button::Back => FLAT,
            _ => faded(SEE_THROUGH, fade),
        };
        let down = y + 5.0 * (1.0 - fade);
        // A box of 20 with its padding inside of the button's.
        framed(c, [x, down, 20.0, 20.0], ground, border)?;
        let u = match button {
            Button::Left => 0.0,
            Button::Close => 16.0,
            Button::Right => 32.0,
            Button::Identify => 48.0,
            Button::Replay => 64.0,
            Button::Slow => 96.0,
            Button::Back => {
                return super::PAGES.with_borrow(|pages| {
                    match pages.len().checked_sub(2).map(|i| &pages[i].stack) {
                        Some(stack) => item(c, stack, [x - 2.0, y - 2.0], 1.5),
                        None => icon(c, DISABLE, [x + 2.0, y + 2.0]),
                    }
                });
            }
        };
        icon(c, [u, ROW], [x + 2.0, down + 2.0])?;
        let key = shortcut(button).and_then(|name| keys::label(self.host, name));
        let Some(key) = key else { return Ok(()) };
        let key = self.host.text_string(&key).to_lowercase();
        let at = [x + 18.0, y + 14.0];
        self.centred(c, &key, at, faded(DARKER, fade), true)
    }

    /// What the mouse is on in identify mode.
    fn identified(&self, draw: &mut dyn DrawContext) {
        let stack = self
            .page
            .pick
            .as_ref()
            .and_then(|(_, stack)| stack.as_ref());
        let lines = match stack {
            Some(stack) => {
                let advanced = self.host.gui_options().advanced_item_tooltips;
                items::tooltip_lines(self.host, stack, advanced)
            }
            None => {
                let key = keys::label(self.host, "key.drop");
                let key = key.map_or_else(String::new, |k| self.host.text_string(&k));
                let says = translated_with(self.host, "ponder.ui.identify_mode", &[&key]);
                self.lines(&says, self.w as i32 / 3)
            }
        };
        let _ = draw.gui_tooltip(&lines, self.page.mouse);
    }
}
