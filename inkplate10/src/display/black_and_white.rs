use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::{
    geometry::Point,
    pixelcolor::{Gray2, GrayColor},
};

use super::{CleanMode, DataBits, Driver, HEIGHT, Orientation, OutOfSpaceError, WIDTH, pin_lut};
use crate::PinSet;

pub mod partial;

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct ColorBits(u8);

impl ColorBits {
    fn set_bit(&mut self, bit: usize) {
        self.0 |= 1 << bit;
    }

    fn clear_bit(&mut self, bit: usize) {
        self.0 &= !(1 << bit);
    }
}

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct ColorChanges([u8; 2]);

impl core::ops::BitAnd for ColorChanges {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self((u16::from_ne_bytes(self.0) & u16::from_ne_bytes(rhs.0)).to_ne_bytes())
    }
}

impl ColorChanges {
    fn lookup_pins(self) -> [PinSet<0>; 2] {
        let Self([d0, d1]) = self;

        [pin_lut(DataBits(d0)), pin_lut(DataBits(d1))]
    }
}

/// 0b0000wxyz to 0b0w0x0y0z
const fn spread_bits(v: u8) -> u8 {
    let v = (v | (v << 2)) & 0x33;
    (v | (v << 1)) & 0x55
}

const fn read_from_lookup_table(lut: &[u8; 16], ColorBits(value): ColorBits) -> ColorChanges {
    let value0 = (value & 0x0F) as usize;
    let value1 = ((value >> 4) & 0x0F) as usize;

    ColorChanges([lut[value0], lut[value1]])
}

const fn white_lut(diffw: ColorBits) -> ColorChanges {
    const LUTW: [u8; 16] = const {
        let mut lutw = [0; 16];

        let mut i = 0_u8;

        while i < lutw.len() as u8 {
            lutw[i as usize] = !spread_bits(i);

            i += 1;
        }

        lutw
    };

    read_from_lookup_table(&LUTW, diffw)
}

const fn black_lut(diffb: ColorBits) -> ColorChanges {
    const LUTB: [u8; 16] = const {
        let mut lutb = [0; 16];

        let mut i = 0_u8;

        while i < lutb.len() as u8 {
            lutb[i as usize] = !(spread_bits(i) << 1);

            i += 1;
        }

        lutb
    };

    read_from_lookup_table(&LUTB, diffb)
}

const COLOR_BUFFER_ROW_SIZE: usize = WIDTH / 8;

pub struct DisplayBuffer<'a> {
    orientation: Orientation,
    current: &'a mut [[ColorBits; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
    new: &'a mut [[ColorBits; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
    changes: &'a mut [[ColorChanges; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> DisplayBuffer<'a> {
    pub fn new(
        current: &'a mut [u8; COLOR_BUFFER_ROW_SIZE * HEIGHT],
        new: &'a mut [u8; COLOR_BUFFER_ROW_SIZE * HEIGHT],
        changes: &'a mut [u8; 2 * COLOR_BUFFER_ROW_SIZE * HEIGHT],
    ) -> Self {
        current.fill(0);
        new.fill(0);
        changes.fill(0);

        let current = zerocopy::transmute_mut!(current);
        let new = zerocopy::transmute_mut!(new);
        let changes = zerocopy::transmute_mut!(changes);

        Self {
            orientation: Orientation::Landscape,
            current,
            new,
            changes,
        }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
        let (current, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
        let (new, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
        let (changes, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

        Ok((Self::new(current, new, changes), buffer))
    }

    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.orientation = orientation;
    }

    pub fn set_pixel(&mut self, point: Point, color: Gray2) {
        fn try_set_pixel(
            this: &mut DisplayBuffer<'_>,
            Point { x, y }: Point,
            color: Gray2,
        ) -> Option<()> {
            let x = usize::try_from(x).ok()?;
            let y = usize::try_from(y).ok()?;

            let x_index = x / 8;
            let x_subindex = x % 8;

            let cell = this.new.get_mut(y)?.get_mut(x_index)?;

            if color == Gray2::BLACK {
                cell.set_bit(x_subindex);
            } else {
                cell.clear_bit(x_subindex);
            }

            Some(())
        }

        let _ = try_set_pixel(self, self.orientation.transform_point(point), color);
    }
}

impl DisplayBuffer<'_> {
    fn prepare_for_full_update(&mut self) -> &[[ColorBits; COLOR_BUFFER_ROW_SIZE]; HEIGHT] {
        self.current.copy_from_slice(self.new);

        self.current
    }
}

impl embedded_graphics::geometry::OriginDimensions for DisplayBuffer<'_> {
    fn size(&self) -> embedded_graphics::geometry::Size {
        self.orientation.display_size()
    }
}

impl embedded_graphics::draw_target::DrawTarget for DisplayBuffer<'_> {
    type Color = Gray2;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        for row in self.new.as_mut_slice() {
            row.fill(ColorBits(if color == Gray2::BLACK { 255 } else { 0 }));
        }

        Ok(())
    }

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for embedded_graphics::Pixel(point, color) in pixels {
            self.set_pixel(point, color);
        }

        Ok(())
    }
}

pub struct PartialDisplayBuffer<'a> {
    orientation: Orientation,
    changes: &'a mut [[ColorChanges; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> PartialDisplayBuffer<'a> {
    pub fn new(changes: &'a mut [u8; 2 * COLOR_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
        changes.fill(0b11111111);

        let changes = zerocopy::transmute_mut!(changes);

        Self {
            orientation: Orientation::Landscape,
            changes,
        }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
        let (changes, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

        Ok((Self::new(changes), buffer))
    }

    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.orientation = orientation;
    }

    pub fn reset(&mut self) {
        for row in self.changes.as_mut_slice() {
            row.fill(ColorChanges([0b11111111, 0b11111111]));
        }
    }

    pub fn set_pixel(&mut self, point: Point, color: Option<Gray2>) {
        fn try_set_pixel(
            this: &mut PartialDisplayBuffer<'_>,
            Point { x, y }: Point,
            color: Option<Gray2>,
        ) -> Option<()> {
            let x = usize::try_from(x).ok()?;
            let y = usize::try_from(y).ok()?;

            let x_index = x / 8;
            let x_cell_index = (x % 8) >= 4;
            let x_bit_index = ((x % 8) % 4) * 2;

            let cell = {
                let ColorChanges([d0, d1]) = this.changes.get_mut(y)?.get_mut(x_index)?;

                if x_cell_index { d1 } else { d0 }
            };

            *cell &= !(0b11 << x_bit_index);
            *cell |= color.map_or(
                0b11,
                |color| if color == Gray2::BLACK { 0b01 } else { 0b10 },
            ) << x_bit_index;

            Some(())
        }

        let _ = try_set_pixel(self, self.orientation.transform_point(point), color);
    }

    pub async fn update(
        &mut self,
        driver: &mut Driver<'_, '_, impl RawMutex>,
        leave_on: bool,
    ) -> Result<(), super::Error> {
        driver.partial_update(self.changes, leave_on).await
    }
}

impl embedded_graphics::geometry::OriginDimensions for PartialDisplayBuffer<'_> {
    fn size(&self) -> embedded_graphics::geometry::Size {
        self.orientation.display_size()
    }
}

impl embedded_graphics::draw_target::DrawTarget for PartialDisplayBuffer<'_> {
    type Color = Gray2;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let value = if color == Gray2::BLACK {
            0b01010101
        } else {
            0b10101010
        };

        for row in self.changes.as_mut_slice() {
            row.fill(ColorChanges([value, value]));
        }

        Ok(())
    }

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for embedded_graphics::Pixel(point, color) in pixels {
            self.set_pixel(point, Some(color));
        }

        Ok(())
    }
}

impl<M: RawMutex> Driver<'_, '_, M> {
    async fn update_black_and_white<T, E>(
        &mut self,
        buffer: impl Future<Output = Result<(T, &[[ColorBits; COLOR_BUFFER_ROW_SIZE]; HEIGHT]), E>>,
        leave_on: bool,
    ) -> Result<Result<T, E>, super::Error> {
        block_if_dropped!({
            let (clean_result, prepare_image_result) = embassy_futures::join::join(
                async {
                    self.eink_on().await?;

                    self.clean(CleanMode::Light, 1).await?;
                    self.clean(CleanMode::Dark, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Light, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Dark, 10).await?;
                    self.clean(CleanMode::Discharge, 1).await?;
                    self.clean(CleanMode::Light, 10).await
                },
                buffer,
            )
            .await;

            clean_result?;

            let (output, buffer) = match prepare_image_result {
                Ok(success) => success,
                Err(error) => return Ok(Err(error)),
            };

            for _ in 0..5 {
                self.vscan_start().await?;

                for [row @ .., last] in buffer.iter().rev() {
                    {
                        let [last0, last1] = black_lut(*last).lookup_pins();

                        self.hscan_start(last1);
                        self.data_pins_write(last0);
                    }

                    for data in row.iter().rev().copied().map(black_lut) {
                        let [data0, data1] = data.lookup_pins();

                        self.data_pins_write(data1);
                        self.data_pins_write(data0);
                    }

                    self.data_pins_write(PinSet::EMPTY);
                    self.hscan_end();
                }

                embassy_time::Timer::after_micros(230).await;
            }

            self.clean(CleanMode::Discharge, 2).await?;
            self.clean(CleanMode::Skip, 1).await?;

            self.vscan_start().await?;

            if !leave_on {
                self.eink_off().await?;
            }

            Ok(Ok(output))
        })
    }

    async fn partial_update(
        &mut self,
        buffer_changes: &[[ColorChanges; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), super::Error> {
        block_if_dropped!({
            self.eink_on().await?;

            for _ in 0..5 {
                self.vscan_start().await?;

                for [row @ .., last] in buffer_changes.iter().rev() {
                    {
                        let [data_pins_0, data_pins_1] = last.lookup_pins();

                        self.hscan_start(data_pins_1);
                        self.data_pins_write(data_pins_0);
                    }

                    for [data_pins_0, data_pins_1] in
                        row.iter().rev().map(|changes| changes.lookup_pins())
                    {
                        self.data_pins_write(data_pins_1);
                        self.data_pins_write(data_pins_0);
                    }

                    self.data_pins_write(PinSet::EMPTY);
                    self.hscan_end();
                }

                embassy_time::Timer::after_micros(230).await;
            }

            self.clean(CleanMode::Discharge, 2).await?;
            self.clean(CleanMode::Skip, 1).await?;
            self.vscan_start().await?;

            if !leave_on {
                self.eink_off().await?;
            }

            Ok(())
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
    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.buffer.set_orientation(orientation);
    }

    pub fn with_orientation(mut self, orientation: Orientation) -> Self {
        self.set_orientation(orientation);

        self
    }

    pub fn set_pixel(&mut self, point: Point, color: Gray2) {
        self.buffer.set_pixel(point, color);
    }

    pub async fn update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        self.driver
            .update_black_and_white(
                async { Ok(((), self.buffer.prepare_for_full_update())) },
                leave_on,
            )
            .await
            .map(crate::ignore_infallible)
    }

    pub async fn partial_update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        for ((&current, &new), changes) in self
            .buffer
            .current
            .iter()
            .flatten()
            .zip(self.buffer.new.iter().flatten())
            .zip(self.buffer.changes.iter_mut().flatten())
        {
            let diffw = ColorBits(!new.0 & current.0);
            let diffb = ColorBits(new.0 & !current.0);

            *changes = white_lut(diffw) & black_lut(diffb);
        }

        self.driver
            .partial_update(self.buffer.changes, leave_on)
            .await?;

        self.buffer.current.copy_from_slice(self.buffer.new);

        Ok(())
    }

    pub async fn try_prepare_image_and_update<T, E>(
        &mut self,
        prepare_image: impl AsyncFnOnce(&mut DisplayBuffer<'_>) -> Result<T, E>,
        leave_on: bool,
    ) -> Result<Result<T, E>, super::Error> {
        self.driver
            .update_black_and_white(
                async {
                    prepare_image(self.buffer)
                        .await
                        .map(|output| (output, self.buffer.prepare_for_full_update()))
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
    type Color = Gray2;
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
