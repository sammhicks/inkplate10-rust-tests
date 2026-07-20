use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::{
    geometry::Point,
    pixelcolor::{Gray4, GrayColor},
};

use super::{CleanMode, Driver, HEIGHT, OutOfSpaceError, WIDTH};
use crate::{ConstPinSet, PinSet};

/// The color of four pixels, stored as two sets of 0b0aaa0bbb;
#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
#[repr(transparent)]
struct ColorBits([u8; 2]);

const PHASE_COUNT: usize = 9;

static WAVEFORM3BIT: [[u8; PHASE_COUNT]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 1, 0],
    [0, 0, 0, 2, 2, 2, 1, 1, 0],
    [0, 0, 2, 1, 1, 2, 2, 1, 0],
    [0, 1, 2, 2, 1, 2, 2, 1, 0],
    [0, 0, 2, 1, 2, 2, 2, 1, 0],
    [0, 2, 2, 2, 2, 2, 2, 1, 0],
    [0, 0, 0, 0, 0, 2, 1, 2, 0],
    [0, 0, 0, 2, 2, 2, 2, 2, 0],
];

#[derive(Clone, Copy)]
struct PinSetPair {
    lower: ConstPinSet<0>,
    higher: ConstPinSet<0>,
}

struct PhaseLookupTable {
    entries: [PinSetPair; 256],
}

impl PhaseLookupTable {
    const EMPTY: Self = Self {
        entries: [PinSetPair {
            lower: PinSet::EMPTY.into_const(),
            higher: PinSet::EMPTY.into_const(),
        }; 256],
    };

    const fn new(phase_index: usize) -> Self {
        let mut table = Self::EMPTY;

        let mut i = 0;

        while i < table.entries.len() {
            // Map a 4-bit lookup into a 3-bit lookup by discarding the LSB.
            let waveform_index = i >> 1;

            let lower_data_bits = (WAVEFORM3BIT[waveform_index & 0b111][phase_index])
                | (WAVEFORM3BIT[(waveform_index >> 4) & 0b111][phase_index] << 2);
            let higher_data_bits = lower_data_bits << 4;

            table.entries[i] = PinSetPair {
                lower: super::pin_lut(super::DataBits(lower_data_bits)).into_const(),
                higher: super::pin_lut(super::DataBits(higher_data_bits)).into_const(),
            };

            i += 1;
        }

        table
    }

    fn lookup(&self, &ColorBits([lower, higher]): &ColorBits) -> PinSet<0> {
        self.entries[usize::from(lower)].lower | self.entries[usize::from(higher)].higher
    }
}

static GRAYSCALE_LUT: [PhaseLookupTable; PHASE_COUNT] = const {
    let mut grayscale_lut = [PhaseLookupTable::EMPTY; PHASE_COUNT];

    let mut phase_index = 0;

    while phase_index < PHASE_COUNT {
        grayscale_lut[phase_index] = PhaseLookupTable::new(phase_index);

        phase_index += 1;
    }

    grayscale_lut
};

const DISPLAY_BUFFER_ROW_SIZE: usize = WIDTH / 4;

pub struct DisplayBuffer<'a> {
    orientation: super::Orientation,
    current: &'a mut [[ColorBits; DISPLAY_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> DisplayBuffer<'a> {
    pub fn new(current: &'a mut [u8; 2 * DISPLAY_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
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

            let x_index = x >> 2;
            let x_nibble_index = x & 0b11;

            let x_nibble_bit_index = x_nibble_index * 4;

            let ColorBits(bytes) = this.current.get_mut(y)?.get_mut(x_index)?;

            *bytes = (((!(0b1111 << x_nibble_bit_index)) & u16::from_le_bytes(*bytes))
                | ((u16::from(color.luma())) << x_nibble_bit_index))
                .to_le_bytes();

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
        // let luma = color.luma() >> 1;
        let luma = color.luma();

        for row in self.current.as_mut_slice() {
            row.fill(ColorBits([luma | (luma << 4), luma | (luma << 4)]));
        }

        Ok(())
    }
}

impl<'a, 'b, M: RawMutex> super::Driver<'a, 'b, M> {
    async fn update_grayscale<T, E>(
        &mut self,
        buffer: impl Future<Output = Result<(T, &[[ColorBits; DISPLAY_BUFFER_ROW_SIZE]; HEIGHT]), E>>,
        leave_on: bool,
    ) -> Result<Result<T, E>, super::Error> {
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

            let (output, buffer) = match prepare_image_result {
                Ok(success) => success,
                Err(error) => return Ok(Err(error)),
            };

            for phase_table in &GRAYSCALE_LUT {
                self.vscan_start().await?;

                for [row @ .., last] in buffer.iter().rev() {
                    self.hscan_start(phase_table.lookup(last));

                    for data in row.iter().rev() {
                        self.data_pins_write(phase_table.lookup(data));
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

            Ok(Ok(output))
        })
    }
}

pub struct Display<'a, 'b, 'c, 'd, 'e, M: RawMutex> {
    driver: &'a mut Driver<'b, 'c, M>,
    buffer: &'d mut DisplayBuffer<'e>,
}

impl<'a, 'b, 'c, 'd, 'e, M: RawMutex> Display<'a, 'b, 'c, 'd, 'e, M> {
    pub fn new(driver: &'a mut Driver<'b, 'c, M>, buffer: &'d mut DisplayBuffer<'e>) -> Self {
        Self { driver, buffer }
    }

    pub fn driver(&mut self) -> &mut Driver<'b, 'c, M> {
        self.driver
    }
}

impl<M: RawMutex> Display<'_, '_, '_, '_, '_, M> {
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
            .update_grayscale(async { Ok(((), &*self.buffer.current)) }, leave_on)
            .await
            .map(crate::ignore_infallible)
    }

    pub async fn try_prepare_image_and_update<T, E>(
        &mut self,
        prepare_image: impl AsyncFnOnce(&mut DisplayBuffer<'_>) -> Result<T, E>,
        leave_on: bool,
    ) -> Result<Result<T, E>, super::Error> {
        self.driver
            .update_grayscale(
                async {
                    prepare_image(self.buffer)
                        .await
                        .map(|output| (output, &*self.buffer.current))
                },
                leave_on,
            )
            .await
    }

    pub async fn prepare_image_and_update<T>(
        &mut self,
        prepare_image: impl AsyncFnOnce(&mut DisplayBuffer<'_>) -> T,
        leave_on: bool,
    ) -> Result<T, super::Error> {
        self.try_prepare_image_and_update(async |buffer| Ok(prepare_image(buffer).await), leave_on)
            .await
            .map(crate::ignore_infallible)
    }
}

impl<M: RawMutex> embedded_graphics::geometry::OriginDimensions for Display<'_, '_, '_, '_, '_, M> {
    fn size(&self) -> embedded_graphics::geometry::Size {
        self.buffer.size()
    }
}

impl<M: RawMutex> embedded_graphics::draw_target::DrawTarget for Display<'_, '_, '_, '_, '_, M> {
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
