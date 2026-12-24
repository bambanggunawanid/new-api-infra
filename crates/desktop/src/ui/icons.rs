use gpui_kit::{App, Hsla, IntoElement, PathBuilder, Pixels, Styled as _, canvas, point, px};

use super::look::Look;

/// The few signs of the app. Straight lines on a grid of 16, square like everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Search,
    Home,
    Key,
    Settings,
    Close,
    Down,
    Left,
    Right,
    More,
    Stop,
    Check,
    Pin,
    File,
    List,
}

type Line = &'static [(f32, f32)];

impl Icon {
    fn lines(self) -> &'static [Line] {
        match self {
            Self::Plus => &[&[(8.0, 2.5), (8.0, 13.5)], &[(2.5, 8.0), (13.5, 8.0)]],
            Self::Search => {
                &[&[(2.5, 2.5), (10.5, 2.5), (10.5, 10.5), (2.5, 10.5), (2.5, 1.7)], &[(10.5, 10.5), (14.2, 14.2)]]
            }
            // Four tiles: Home is the floor.
            Self::Home => &[
                &[(2.0, 2.0), (14.0, 2.0), (14.0, 14.0), (2.0, 14.0), (2.0, 1.2)],
                &[(8.0, 2.0), (8.0, 14.0)],
                &[(2.0, 8.0), (14.0, 8.0)],
            ],
            Self::Key => &[
                &[(2.0, 4.5), (7.5, 4.5), (7.5, 11.5), (2.0, 11.5), (2.0, 3.7)],
                &[(7.5, 8.0), (14.5, 8.0), (14.5, 11.5)],
                &[(11.3, 8.0), (11.3, 10.8)],
            ],
            Self::Settings => &[
                &[(1.5, 4.5), (14.5, 4.5)],
                &[(1.5, 11.5), (14.5, 11.5)],
                &[(5.0, 2.0), (5.0, 7.0)],
                &[(11.0, 9.0), (11.0, 14.0)],
            ],
            Self::Close => &[&[(3.0, 3.0), (13.0, 13.0)], &[(13.0, 3.0), (3.0, 13.0)]],
            Self::Down => &[&[(3.5, 6.0), (8.0, 10.5), (12.5, 6.0)]],
            Self::Left => &[&[(10.0, 3.5), (5.5, 8.0), (10.0, 12.5)]],
            Self::Right => &[&[(6.0, 3.5), (10.5, 8.0), (6.0, 12.5)]],
            Self::More => &[&[(2.0, 8.0), (4.0, 8.0)], &[(7.0, 8.0), (9.0, 8.0)], &[(12.0, 8.0), (14.0, 8.0)]],
            Self::Stop => &[&[(4.0, 8.0), (12.0, 8.0)]],
            Self::Check => &[&[(2.5, 8.5), (6.3, 12.3), (13.5, 4.0)]],
            Self::Pin => &[&[(4.0, 2.0), (12.0, 2.0)], &[(8.0, 2.0), (8.0, 14.5)], &[(3.0, 8.5), (13.0, 8.5)]],
            Self::List => &[&[(2.0, 4.0), (14.0, 4.0)], &[(2.0, 8.0), (14.0, 8.0)], &[(2.0, 12.0), (14.0, 12.0)]],
            Self::File => &[&[(3.0, 1.8), (10.0, 1.8), (13.0, 4.8), (13.0, 14.2), (3.0, 14.2), (3.0, 1.0)]],
        }
    }

    fn weight(self) -> f32 {
        match self {
            // The square of Stop is one very thick line.
            Self::Stop => 8.0,
            Self::More => 2.2,
            _ => 1.6,
        }
    }

    /// The sign in a colour, `across` pixels wide.
    pub fn draw(self, across: Pixels, colour: Hsla) -> impl IntoElement + use<> {
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let unit = bounds.size.width.as_f32() / 16.0;
                for line in self.lines() {
                    let mut path = PathBuilder::stroke(px(self.weight() * unit));
                    for (n, (x, y)) in line.iter().enumerate() {
                        let to = bounds.origin + point(px(x * unit), px(y * unit));
                        if n == 0 { path.move_to(to) } else { path.line_to(to) }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour);
                    }
                }
            },
        )
        .size(across)
        .flex_none()
    }

    /// The sign at its usual size beside text.
    pub fn small(self, colour: Hsla, cx: &App) -> impl IntoElement + use<> {
        self.draw(Look::of(cx).s(15.0), colour)
    }
}
