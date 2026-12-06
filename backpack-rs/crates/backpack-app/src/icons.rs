//! Line icons, drawn with the painter on a 16-unit grid — no icon font, so
//! they are crisp at any size and take any colour.

use egui::{Color32, Painter, Pos2, Shape, Stroke, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Check,
    X,
    Plus,
    Folder,
    /// Stacked sheets: materials, PBR sets.
    Layers,
    Image,
    /// Models.
    Cube,
    /// Quixel.
    Sparkle,
    /// The library root.
    Archive,
    Sun,
    Grid,
    List,
    /// Compact rows.
    Rows,
    /// Sub-folders.
    Tree,
    Clock,
    Refresh,
    Tag,
    /// Corner brackets: resolution.
    Frame,
    Info,
    Alert,
    Sliders,
    Download,
    Panel,
    Trash,
    Send,
    Inbox,
    Graph,
    Note,
    File,
    /// Sphere: the 3D view.
    Globe,
    /// Wiring.
    Link,
    Copy,
    /// Arrow out of a box: open.
    Open,
    /// A shot: a film frame.
    Film,
    Play,
    Pause,
    /// Previous / next frame.
    StepBack,
    StepForward,
    /// Two images side by side.
    Compare,
}

/// The icon a library folder gets, by its name on disk.
pub fn for_folder(disk_name: &str, depth: usize) -> Icon {
    match disk_name.to_ascii_lowercase().as_str() {
        _ if depth == 0 => Icon::Archive,
        "materials" | "pbr_materials" | "surface" | "smartmaterial" => Icon::Layers,
        "images" | "textures" | "photos" | "atlas" | "brush" => Icon::Image,
        "models" | "3d_assets" | "3d" => Icon::Cube,
        "quixel" | "downloaded" => Icon::Sparkle,
        "hdri" => Icon::Sun,
        _ => Icon::Folder,
    }
}

/// Paint `icon` centred at `center` in a `size`-point box.
pub fn paint(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let s = size / 16.0;
    let o = center - vec2(8.0, 8.0) * s;
    let p = |x: f32, y: f32| o + vec2(x, y) * s;
    let stroke = Stroke::new((1.3 * s).clamp(1.0, 1.6), color);
    let line = |pts: &[(f32, f32)]| {
        painter.add(Shape::line(pts.iter().map(|&(x, y)| p(x, y)).collect(), stroke));
    };
    let closed = |pts: &[(f32, f32)]| {
        painter.add(Shape::closed_line(pts.iter().map(|&(x, y)| p(x, y)).collect(), stroke));
    };
    let circle = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(p(x, y), r * s, stroke);
    };
    let dot = |x: f32, y: f32, r: f32| {
        painter.circle_filled(p(x, y), r * s, color);
    };
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let n = 14;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                p(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        painter.add(Shape::line(pts, stroke));
    };
    match icon {
        Icon::Search => {
            circle(7.0, 7.0, 4.5);
            line(&[(10.4, 10.4), (14.0, 14.0)]);
        }
        Icon::Check => line(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]),
        Icon::X => {
            line(&[(4.0, 4.0), (12.0, 12.0)]);
            line(&[(12.0, 4.0), (4.0, 12.0)]);
        }
        Icon::Plus => {
            line(&[(8.0, 3.0), (8.0, 13.0)]);
            line(&[(3.0, 8.0), (13.0, 8.0)]);
        }
        Icon::Folder => closed(&[(2.0, 4.0), (6.2, 4.0), (7.6, 5.6), (14.0, 5.6), (14.0, 12.6), (2.0, 12.6)]),
        Icon::Layers => {
            closed(&[(8.0, 2.4), (14.0, 5.4), (8.0, 8.4), (2.0, 5.4)]);
            line(&[(2.0, 8.2), (8.0, 11.2), (14.0, 8.2)]);
            line(&[(2.0, 11.0), (8.0, 14.0), (14.0, 11.0)]);
        }
        Icon::Image => {
            closed(&[(2.0, 3.0), (14.0, 3.0), (14.0, 13.0), (2.0, 13.0)]);
            circle(5.6, 6.4, 1.2);
            line(&[(2.4, 12.2), (6.6, 8.6), (9.0, 10.6), (11.2, 8.4), (13.6, 10.8)]);
        }
        Icon::Cube => {
            closed(&[(8.0, 1.8), (13.6, 5.0), (13.6, 11.0), (8.0, 14.2), (2.4, 11.0), (2.4, 5.0)]);
            line(&[(2.4, 5.0), (8.0, 8.2), (13.6, 5.0)]);
            line(&[(8.0, 8.2), (8.0, 14.2)]);
        }
        Icon::Sparkle => {
            closed(&[(8.0, 1.8), (9.5, 6.5), (14.2, 8.0), (9.5, 9.5), (8.0, 14.2), (6.5, 9.5), (1.8, 8.0), (6.5, 6.5)])
        }
        Icon::Archive => {
            closed(&[(2.0, 3.0), (14.0, 3.0), (14.0, 6.0), (2.0, 6.0)]);
            line(&[(3.2, 6.0), (3.2, 13.2), (12.8, 13.2), (12.8, 6.0)]);
            line(&[(6.4, 8.8), (9.6, 8.8)]);
        }
        Icon::Sun => {
            circle(8.0, 8.0, 2.8);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                line(&[(8.0 + 4.6 * a.cos(), 8.0 + 4.6 * a.sin()), (8.0 + 6.2 * a.cos(), 8.0 + 6.2 * a.sin())]);
            }
        }
        Icon::Grid => {
            for (x, y) in [(2.5, 2.5), (9.0, 2.5), (2.5, 9.0), (9.0, 9.0)] {
                closed(&[(x, y), (x + 4.5, y), (x + 4.5, y + 4.5), (x, y + 4.5)]);
            }
        }
        Icon::List => {
            for y in [4.0, 8.0, 12.0] {
                dot(3.0, y, 0.8);
                line(&[(5.6, y), (13.6, y)]);
            }
        }
        Icon::Rows => {
            for y in [3.5, 6.5, 9.5, 12.5] {
                line(&[(2.5, y), (13.5, y)]);
            }
        }
        Icon::Tree => {
            line(&[(4.0, 2.5), (4.0, 11.5), (8.0, 11.5)]);
            line(&[(4.0, 6.0), (8.0, 6.0)]);
            closed(&[(9.0, 4.4), (13.6, 4.4), (13.6, 7.6), (9.0, 7.6)]);
            closed(&[(9.0, 9.9), (13.6, 9.9), (13.6, 13.1), (9.0, 13.1)]);
        }
        Icon::Clock => {
            circle(8.0, 8.0, 5.8);
            line(&[(8.0, 4.8), (8.0, 8.0), (10.4, 9.4)]);
        }
        Icon::Refresh => {
            arc(8.0, 8.0, 5.6, 0.0, 300.0);
            line(&[(13.4, 2.4), (13.4, 5.6), (10.2, 5.6)]);
        }
        Icon::Tag => {
            closed(&[(2.4, 2.4), (8.0, 2.4), (13.8, 8.2), (8.2, 13.8), (2.4, 8.0)]);
            dot(5.4, 5.4, 0.9);
        }
        Icon::Frame => {
            line(&[(2.5, 6.0), (2.5, 2.5), (6.0, 2.5)]);
            line(&[(10.0, 2.5), (13.5, 2.5), (13.5, 6.0)]);
            line(&[(13.5, 10.0), (13.5, 13.5), (10.0, 13.5)]);
            line(&[(6.0, 13.5), (2.5, 13.5), (2.5, 10.0)]);
        }
        Icon::Info => {
            circle(8.0, 8.0, 5.8);
            line(&[(8.0, 7.4), (8.0, 11.0)]);
            dot(8.0, 5.2, 0.8);
        }
        Icon::Alert => {
            closed(&[(8.0, 2.4), (14.2, 13.2), (1.8, 13.2)]);
            line(&[(8.0, 6.4), (8.0, 9.6)]);
            dot(8.0, 11.3, 0.8);
        }
        Icon::Sliders => {
            line(&[(2.5, 5.0), (7.6, 5.0)]);
            line(&[(11.4, 5.0), (13.5, 5.0)]);
            circle(9.5, 5.0, 1.8);
            line(&[(2.5, 11.0), (4.6, 11.0)]);
            line(&[(8.4, 11.0), (13.5, 11.0)]);
            circle(6.5, 11.0, 1.8);
        }
        Icon::Download => {
            line(&[(8.0, 2.4), (8.0, 10.2)]);
            line(&[(4.6, 6.8), (8.0, 10.2), (11.4, 6.8)]);
            line(&[(2.6, 10.6), (2.6, 13.4), (13.4, 13.4), (13.4, 10.6)]);
        }
        Icon::Panel => {
            closed(&[(2.0, 3.0), (14.0, 3.0), (14.0, 13.0), (2.0, 13.0)]);
            line(&[(6.2, 3.0), (6.2, 13.0)]);
        }
        Icon::Trash => {
            line(&[(2.8, 4.6), (13.2, 4.6)]);
            line(&[(6.0, 4.6), (6.0, 2.8), (10.0, 2.8), (10.0, 4.6)]);
            line(&[(4.0, 4.6), (4.8, 13.4), (11.2, 13.4), (12.0, 4.6)]);
        }
        Icon::Send => {
            closed(&[(2.2, 7.6), (13.8, 2.2), (9.0, 13.8), (7.4, 9.0)]);
            line(&[(7.4, 9.0), (13.8, 2.2)]);
        }
        Icon::Inbox => {
            line(&[(2.4, 9.0), (5.4, 9.0), (6.4, 11.0), (9.6, 11.0), (10.6, 9.0), (13.6, 9.0)]);
            closed(&[(2.4, 9.0), (4.6, 3.4), (11.4, 3.4), (13.6, 9.0), (13.6, 13.0), (2.4, 13.0)]);
        }
        Icon::Graph => {
            line(&[(4.4, 4.6), (11.6, 5.4)]);
            line(&[(4.4, 4.6), (8.0, 11.6)]);
            line(&[(11.6, 5.4), (8.0, 11.6)]);
            for (x, y) in [(4.0, 4.4), (12.0, 5.4), (8.0, 12.0)] {
                painter.circle_filled(p(x, y), 1.9 * s, color);
            }
        }
        Icon::Note => {
            closed(&[(3.6, 2.2), (12.4, 2.2), (12.4, 13.8), (3.6, 13.8)]);
            line(&[(6.0, 5.8), (10.0, 5.8)]);
            line(&[(6.0, 8.2), (10.0, 8.2)]);
            line(&[(6.0, 10.6), (8.6, 10.6)]);
        }
        Icon::File => {
            closed(&[(3.6, 2.2), (9.4, 2.2), (12.4, 5.2), (12.4, 13.8), (3.6, 13.8)]);
            line(&[(9.4, 2.2), (9.4, 5.2), (12.4, 5.2)]);
        }
        Icon::Globe => {
            circle(8.0, 8.0, 5.8);
            let n = 16;
            let ellipse: Vec<Pos2> = (0..=n)
                .map(|i| {
                    let a = (i as f32 / n as f32) * std::f32::consts::TAU;
                    p(8.0 + 5.8 * a.cos(), 8.0 + 2.3 * a.sin())
                })
                .collect();
            painter.add(Shape::line(ellipse, stroke));
        }
        Icon::Link => {
            circle(4.0, 4.6, 1.9);
            circle(12.0, 11.4, 1.9);
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p(4.0, 6.5), p(4.0, 11.6), p(12.0, 4.4), p(12.0, 9.5)],
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
        }
        Icon::Copy => {
            closed(&[(5.6, 5.6), (13.4, 5.6), (13.4, 13.4), (5.6, 13.4)]);
            line(&[(10.4, 3.2), (10.4, 2.6), (2.6, 2.6), (2.6, 10.4), (3.2, 10.4)]);
        }
        Icon::Open => {
            line(&[(7.0, 3.4), (3.0, 3.4), (3.0, 13.0), (12.6, 13.0), (12.6, 9.0)]);
            line(&[(9.6, 2.6), (13.4, 2.6), (13.4, 6.4)]);
            line(&[(13.4, 2.6), (7.6, 8.4)]);
        }
        Icon::Film => {
            closed(&[(2.0, 3.0), (14.0, 3.0), (14.0, 13.0), (2.0, 13.0)]);
            line(&[(4.8, 3.0), (4.8, 13.0)]);
            line(&[(11.2, 3.0), (11.2, 13.0)]);
            line(&[(2.0, 8.0), (4.8, 8.0)]);
            line(&[(11.2, 8.0), (14.0, 8.0)]);
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(vec![p(4.5, 2.8), p(13.0, 8.0), p(4.5, 13.2)], color, Stroke::NONE));
        }
        Icon::Pause => {
            for x in [4.2, 9.4] {
                painter.rect_filled(egui::Rect::from_min_max(p(x, 3.0), p(x + 2.6, 13.0)), 0.8 * s, color);
            }
        }
        Icon::StepBack => {
            line(&[(4.0, 3.5), (4.0, 12.5)]);
            painter.add(Shape::convex_polygon(vec![p(12.5, 3.5), p(12.5, 12.5), p(5.5, 8.0)], color, Stroke::NONE));
        }
        Icon::StepForward => {
            line(&[(12.0, 3.5), (12.0, 12.5)]);
            painter.add(Shape::convex_polygon(vec![p(3.5, 3.5), p(10.5, 8.0), p(3.5, 12.5)], color, Stroke::NONE));
        }
        Icon::Compare => {
            closed(&[(2.0, 3.0), (14.0, 3.0), (14.0, 13.0), (2.0, 13.0)]);
            line(&[(8.0, 1.6), (8.0, 14.4)]);
        }
    }
}

/// A chevron pointing down at `angle` 0, rotating clockwise (radians) —
/// animated by collapsible headers.
pub fn chevron(painter: &Painter, center: Pos2, size: f32, angle: f32, color: Color32) {
    let (sin, cos) = angle.sin_cos();
    let rot = |x: f32, y: f32| center + vec2(x * cos - y * sin, x * sin + y * cos) * size;
    let stroke = Stroke::new((size / 6.5).clamp(1.2, 1.6), color);
    painter.add(Shape::line(vec![rot(-0.5, -0.25), rot(0.0, 0.25), rot(0.5, -0.25)], stroke));
}
