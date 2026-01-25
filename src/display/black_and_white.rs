use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::{geometry::Point, pixelcolor::Gray2, prelude::GrayColor};

use super::{CleanMode, DataBits, Driver, HEIGHT, OutOfSpaceError, WIDTH, pin_lut};
use crate::PinSet;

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
        let pregen = [
            0xFF, 0xFE, 0xFB, 0xFA, 0xEF, 0xEE, 0xEB, 0xEA, 0xBF, 0xBE, 0xBB, 0xBA, 0xAF, 0xAE,
            0xAB, 0xAA,
        ];

        let mut calculated = [0; 16];

        let mut i = 0_u8;

        while i < calculated.len() as u8 {
            let v = !spread_bits(i);

            if pregen[i as usize] != v {
                panic!();
            }

            calculated[i as usize] = v;

            i += 1;
        }

        calculated
    };

    read_from_lookup_table(&LUTW, diffw)
}

const fn black_lut(diffb: ColorBits) -> ColorChanges {
    const LUTB: [u8; 16] = const {
        let pregen = [
            0xFF, 0xFD, 0xF7, 0xF5, 0xDF, 0xDD, 0xD7, 0xD5, 0x7F, 0x7D, 0x77, 0x75, 0x5F, 0x5D,
            0x57, 0x55,
        ];

        let mut calculated = [0; 16];

        let mut i = 0_u8;

        while i < calculated.len() as u8 {
            let v = !(spread_bits(i) << 1);

            if pregen[i as usize] != v {
                panic!();
            }

            calculated[i as usize] = v;

            i += 1;
        }

        calculated
    };

    read_from_lookup_table(&LUTB, diffb)
}

const BLACK_AND_WHITE_BUFFER_ROW_SIZE: usize = WIDTH / 8;

pub struct Buffer<'a> {
    buffer_current: &'a mut [[ColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[ColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[ColorChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> Buffer<'a> {
    pub fn new(
        buffer_current: &'a mut [u8; BLACK_AND_WHITE_BUFFER_ROW_SIZE * HEIGHT],
        buffer_new: &'a mut [u8; BLACK_AND_WHITE_BUFFER_ROW_SIZE * HEIGHT],
        buffer_changes: &'a mut [u8; 2 * BLACK_AND_WHITE_BUFFER_ROW_SIZE * HEIGHT],
    ) -> Self {
        buffer_current.fill(0);
        buffer_new.fill(0);
        buffer_changes.fill(0);

        let buffer_current = zerocopy::transmute_mut!(buffer_current);
        let buffer_new = zerocopy::transmute_mut!(buffer_new);
        let buffer_changes = zerocopy::transmute_mut!(buffer_changes);

        Self {
            buffer_current,
            buffer_new,
            buffer_changes,
        }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
        let (buffer_current, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
        let (buffer_new, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
        let (buffer_changes, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

        Ok((
            Self::new(buffer_current, buffer_new, buffer_changes),
            buffer,
        ))
    }
}

impl<'a, 'b, M: RawMutex> Driver<'a, 'b, M> {
    async fn update_black_and_white(
        &mut self,
        buffer: &[[ColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), super::Error> {
        self.eink_on().await?;

        self.clean(CleanMode::Clean0, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;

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

        self.clean(CleanMode::Clean2, 2).await?;
        self.clean(CleanMode::Clean3, 1).await?;

        self.vscan_start().await?;

        if !leave_on {
            self.eink_off().await?;
        }

        Ok(())
    }

    async fn partial_update(
        &mut self,
        buffer_changes: &[[ColorChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), super::Error> {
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

        self.clean(CleanMode::Clean2, 2).await?;
        self.clean(CleanMode::Clean3, 1).await?;
        self.vscan_start().await?;

        if !leave_on {
            self.eink_off().await?;
        }

        Ok(())
    }
}

pub struct BlackAndWhiteDisplay<'a, 'b, 'c, M: RawMutex> {
    driver: &'a mut Driver<'b, 'c, M>,
    buffer_current: &'a mut [[ColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[ColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[ColorChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b, 'c, M: RawMutex> BlackAndWhiteDisplay<'a, 'b, 'c, M> {
    pub fn new(
        driver: &'a mut Driver<'b, 'c, M>,
        Buffer {
            buffer_current,
            buffer_new,
            buffer_changes,
        }: &'a mut Buffer<'_>,
    ) -> Self {
        Self {
            driver,
            buffer_current,
            buffer_new,
            buffer_changes,
        }
    }
}

impl<M: RawMutex> BlackAndWhiteDisplay<'_, '_, '_, M> {
    pub fn set_pixel(&mut self, point: Point, color: Gray2) {
        fn try_set_pixel<M: RawMutex>(
            this: &mut BlackAndWhiteDisplay<'_, '_, '_, M>,
            Point { x, y }: Point,
            color: Gray2,
        ) -> Option<()> {
            let x = usize::try_from(x).ok()?;
            let y = usize::try_from(y).ok()?;

            let x_index = x / 8;
            let x_subindex = x % 8;

            let cell = this.buffer_new.get_mut(y)?.get_mut(x_index)?;

            if color == Gray2::BLACK {
                cell.set_bit(x_subindex);
            } else {
                cell.clear_bit(x_subindex);
            }

            Some(())
        }

        let _ = try_set_pixel(self, point, color);
    }

    pub async fn update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        self.buffer_current.copy_from_slice(self.buffer_new);

        self.driver
            .update_black_and_white(self.buffer_current, leave_on)
            .await
    }

    pub async fn partial_update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        for ((&current, &new), changes) in self
            .buffer_current
            .iter()
            .flatten()
            .zip(self.buffer_new.iter().flatten())
            .zip(self.buffer_changes.iter_mut().flatten())
        {
            let diffw = ColorBits(!new.0 & current.0);
            let diffb = ColorBits(new.0 & !current.0);

            *changes = white_lut(diffw) & black_lut(diffb);
        }

        self.driver
            .partial_update(self.buffer_changes, leave_on)
            .await?;

        self.buffer_current.copy_from_slice(self.buffer_new);

        Ok(())
    }
}

impl<M: RawMutex> embedded_graphics::geometry::OriginDimensions
    for BlackAndWhiteDisplay<'_, '_, '_, M>
{
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl<M: RawMutex> embedded_graphics::draw_target::DrawTarget
    for BlackAndWhiteDisplay<'_, '_, '_, M>
{
    type Color = Gray2;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        for row in self.buffer_new.as_mut_slice() {
            row.fill(ColorBits(if color.luma() > 0 { 0 } else { 255 }));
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
