use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::{
    geometry::Point,
    pixelcolor::{Gray4, GrayColor},
};

use super::{CleanMode, DATA_PIN_INDEXES, Driver, HEIGHT, OutOfSpaceError, WIDTH};
use crate::PinSet;

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct ColorBits(u8);

static WAVEFORM3BIT: [[u8; 9]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 1, 0],
    [0, 0, 0, 2, 2, 2, 1, 1, 0],
    [0, 0, 2, 1, 1, 2, 2, 1, 0],
    [0, 1, 2, 2, 1, 2, 2, 1, 0],
    [0, 0, 2, 1, 2, 2, 2, 1, 0],
    [0, 2, 2, 2, 2, 2, 2, 1, 0],
    [0, 0, 0, 0, 0, 2, 1, 2, 0],
    [0, 0, 0, 2, 2, 2, 2, 2, 0],
];

static GRAYSCALE_LUT: [[(u32, u32); 128]; 9] = const {
    const fn grayscale_lut_value(z: u32) -> u32 {
        let mut value = 0;

        let mut b = 0;

        while b < 8 {
            value |= ((z >> b) & 1) << DATA_PIN_INDEXES[b];

            b += 1;
        }

        value
    }

    let mut grayscale_lut = [[(0, 0); 128]; 9];

    let mut j = 0;

    while j < grayscale_lut.len() {
        let mut i = 0;

        let row = &mut grayscale_lut[j];

        while i < row.len() {
            let z0 = ((WAVEFORM3BIT[i & 0x07][j] << 2) | (WAVEFORM3BIT[(i >> 4) & 0x07][j])) as u32;
            let z1 = z0 << 4;

            row[i] = (grayscale_lut_value(z0), grayscale_lut_value(z1));

            i += 1;
        }

        j += 1;
    }

    grayscale_lut
};

const DISPLAY_BUFFER_ROW_SIZE: usize = WIDTH / 2;

pub struct DisplayBuffer<'a> {
    orientation: super::Orientation,
    current: &'a mut [[ColorBits; DISPLAY_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> DisplayBuffer<'a> {
    pub fn new(current: &'a mut [u8; DISPLAY_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
        current.fill(255);

        let current = zerocopy::transmute_mut!(current);

        Self {
            orientation: super::Orientation::Landscape,
            current,
        }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
        let (current, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

        Ok((Self::new(current), buffer))
    }

    pub fn set_orientation(&mut self, orientation: super::Orientation) {
        self.orientation = orientation;
    }

    pub fn set_pixel(&mut self, point: Point, color: Gray4) {
        fn try_set_pixel(
            this: &mut DisplayBuffer<'_>,
            Point { x, y }: Point,
            color: Gray4,
        ) -> Option<()> {
            let x = usize::try_from(x).ok()?;
            let y = usize::try_from(y).ok()?;

            let x_index = x / 2;
            let x_sub_index = x % 2;
            let cell = this.current.get_mut(y)?.get_mut(x_index)?;

            let color = color.luma() >> 1;

            cell.0 = if x_sub_index > 0 {
                (0xF0 & cell.0) | color
            } else {
                (0x0F & cell.0) | (color << 4)
            };

            Some(())
        }

        let _ = try_set_pixel(self, self.orientation.transform_point(point), color);
    }
}

impl embedded_graphics::geometry::OriginDimensions for DisplayBuffer<'_> {
    fn size(&self) -> embedded_graphics::geometry::Size {
        self.orientation.display_size()
    }
}

impl embedded_graphics::draw_target::DrawTarget for DisplayBuffer<'_> {
    type Color = Gray4;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for embedded_graphics::Pixel(point, color) in pixels {
            self.set_pixel(point, color);
        }

        Ok(())
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();

        for row in self.current.as_mut_slice() {
            row.fill(ColorBits(luma | (luma << 4)));
        }

        Ok(())
    }
}

impl<'a, 'b, M: RawMutex> super::Driver<'a, 'b, M> {
    async fn update_grayscale<E>(
        &mut self,
        buffer: impl Future<Output = Result<&[[ColorBits; DISPLAY_BUFFER_ROW_SIZE]; HEIGHT], E>>,
        leave_on: bool,
    ) -> Result<Result<(), E>, super::Error> {
        block_if_dropped!({
            let (clean_result, prepare_image_result) = embassy_futures::join::join(
                async {
                    self.eink_on().await?;

                    self.clean(CleanMode::Dark, 1).await?;
                    self.clean(CleanMode::Light, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Dark, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Light, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Dark, 10).await
                },
                buffer,
            )
            .await;

            clean_result?;

            let buffer = match prepare_image_result {
                Ok(buffer) => buffer,
                Err(error) => return Ok(Err(error)),
            };

            for glut_row in &GRAYSCALE_LUT {
                let glut_one = |ColorBits(n)| glut_row[usize::from(n & 0b01111111)];
                let glut = |&n0, &n1| PinSet(glut_one(n0).0 | glut_one(n1).1);

                self.vscan_start().await?;

                for [row @ .., last0, last1] in buffer.iter().rev() {
                    self.hscan_start(glut(last0, last1));

                    for [data0, data1] in row.as_chunks().0.iter().rev() {
                        self.data_pins_write(glut(data0, data1));
                    }

                    self.data_pins_write(PinSet::EMPTY);
                    self.hscan_end();
                }

                embassy_time::Timer::after_micros(230).await;
            }

            self.clean(CleanMode::Skip, 1).await?;
            self.vscan_start().await?;

            if !leave_on {
                self.eink_off().await?;
            }

            Ok(Ok(()))
        })
    }
}

pub struct Display<'a, 'b, 'c, M: RawMutex> {
    driver: &'a mut Driver<'b, 'c, M>,
    buffer: &'a mut DisplayBuffer<'b>,
}

impl<'a, 'b, 'c, M: RawMutex> Display<'a, 'b, 'c, M> {
    pub fn new(driver: &'a mut Driver<'b, 'c, M>, buffer: &'a mut DisplayBuffer<'b>) -> Self {
        Self { driver, buffer }
    }

    pub fn driver(&mut self) -> &mut Driver<'b, 'c, M> {
        self.driver
    }
}

impl<M: RawMutex> Display<'_, '_, '_, M> {
    pub fn set_orientation(&mut self, orientation: super::Orientation) {
        self.buffer.set_orientation(orientation);
    }

    pub fn with_orientation(mut self, orientation: super::Orientation) -> Self {
        self.set_orientation(orientation);

        self
    }

    pub fn set_pixel(&mut self, point: Point, color: Gray4) {
        self.buffer.set_pixel(point, color);
    }

    pub async fn update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        self.driver
            .update_grayscale(async { Ok(&*self.buffer.current) }, leave_on)
            .await
            .map(crate::ignore_infallible)
    }
}

impl<'a, M: RawMutex> Display<'_, 'a, '_, M> {
    pub async fn try_prepare_image_and_update<E>(
        &mut self,
        prepare_image: impl AsyncFnOnce(&mut DisplayBuffer<'a>) -> Result<(), E>,
        leave_on: bool,
    ) -> Result<Result<(), E>, super::Error> {
        self.driver
            .update_grayscale(
                async {
                    prepare_image(self.buffer)
                        .await
                        .map(|()| &*self.buffer.current)
                },
                leave_on,
            )
            .await
    }

    pub async fn prepare_image_and_update(
        &mut self,
        prepare_image: impl AsyncFnOnce(&mut DisplayBuffer<'a>),
        leave_on: bool,
    ) -> Result<(), super::Error> {
        self.try_prepare_image_and_update(
            async |buffer| {
                prepare_image(buffer).await;
                Ok(())
            },
            leave_on,
        )
        .await
        .map(crate::ignore_infallible)
    }
}

impl<M: RawMutex> embedded_graphics::geometry::OriginDimensions for Display<'_, '_, '_, M> {
    fn size(&self) -> embedded_graphics::geometry::Size {
        self.buffer.size()
    }
}

impl<M: RawMutex> embedded_graphics::draw_target::DrawTarget for Display<'_, '_, '_, M> {
    type Color = Gray4;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        self.buffer.draw_iter(pixels)
    }

    fn fill_contiguous<I: IntoIterator<Item = Self::Color>>(
        &mut self,
        area: &embedded_graphics::primitives::Rectangle,
        colors: I,
    ) -> Result<(), Self::Error> {
        self.buffer.fill_contiguous(area, colors)
    }

    fn fill_solid(
        &mut self,
        area: &embedded_graphics::primitives::Rectangle,
        color: Self::Color,
    ) -> Result<(), Self::Error> {
        self.buffer.fill_solid(area, color)
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        self.buffer.clear(color)
    }
}
