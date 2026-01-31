use embedded_graphics::geometry::{Point, Size};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Landscape,
    Portrait,
    LandscapeFlipped,
    PortraitFlipped,
}

impl Orientation {
    pub fn display_size(self) -> Size {
        match self {
            Orientation::Landscape | Orientation::LandscapeFlipped => Size {
                width: super::WIDTH as u32,
                height: super::HEIGHT as u32,
            },
            Orientation::Portrait | Orientation::PortraitFlipped => Size {
                width: super::HEIGHT as u32,
                height: super::WIDTH as u32,
            },
        }
    }

    pub fn transform_point(self, point: Point) -> Point {
        let bottom_right = Point {
            x: super::WIDTH as i32 - 1,
            y: super::HEIGHT as i32 - 1,
        };

        match self {
            Orientation::Landscape => point,
            Orientation::Portrait => Point {
                x: point.y,
                y: bottom_right.y - point.x,
            },
            Orientation::LandscapeFlipped => bottom_right - point,
            Orientation::PortraitFlipped => Point {
                x: bottom_right.x - point.y,
                y: point.x,
            },
        }
    }
}
