use embassy_sync::blocking_mutex::raw::RawMutex;
use embedded_graphics::{geometry::Point, pixelcolor::Gray8, prelude::GrayColor};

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

            if row[i].0
                != ((z0 & 0b00000011) << 4)
                    | (((z0 & 0b00001100) >> 2) << 18)
                    | (((z0 & 0b00010000) >> 4) << 23)
                    | (((z0 & 0b11100000) >> 5) << 25)
            {
                panic!();
            }

            if row[i].1
                != ((z1 & 0b00000011) << 4)
                    | (((z1 & 0b00001100) >> 2) << 18)
                    | (((z1 & 0b00010000) >> 4) << 23)
                    | (((z1 & 0b11100000) >> 5) << 25)
            {
                panic!();
            }

            i += 1;
        }

        j += 1;
    }

    grayscale_lut
};

const GRAYSCALE_BUFFER_ROW_SIZE: usize = WIDTH / 2;

pub struct GrayscaleBuffer<'a> {
    buffer: &'a mut [[ColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> GrayscaleBuffer<'a> {
    pub fn new(buffer: &'a mut [u8; GRAYSCALE_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
        buffer.fill(255);

        let buffer = zerocopy::transmute_mut!(buffer);

        Self { buffer }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
        let (buffer, rest) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

        Ok((Self::new(buffer), rest))
    }
}

impl<'a, 'b, M: RawMutex> super::Driver<'a, 'b, M> {
    async fn update_3b(
        &mut self,
        buffer: &[[ColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), super::Error> {
        self.eink_on().await?;

        self.clean(CleanMode::Clean1, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;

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

        self.clean(CleanMode::Clean3, 1).await?;
        self.vscan_start().await?;

        if !leave_on {
            self.eink_off().await?;
        }

        Ok(())
    }
}

pub struct GrayscaleDisplay<'a, 'b, 'c, M: RawMutex> {
    driver: &'a mut Driver<'b, 'c, M>,
    buffer: &'a mut [[ColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b, 'c, M: RawMutex> GrayscaleDisplay<'a, 'b, 'c, M> {
    pub fn new(
        driver: &'a mut Driver<'b, 'c, M>,
        GrayscaleBuffer { buffer }: &'a mut GrayscaleBuffer<'_>,
    ) -> Self {
        Self { driver, buffer }
    }
}

impl<M: RawMutex> GrayscaleDisplay<'_, '_, '_, M> {
    pub fn set_pixel(&mut self, point: Point, color: Gray8) {
        fn try_set_pixel<M: RawMutex>(
            this: &mut GrayscaleDisplay<'_, '_, '_, M>,
            Point { x, y }: Point,
            color: Gray8,
        ) -> Option<()> {
            let x = usize::try_from(x).ok()?;
            let y = usize::try_from(y).ok()?;

            let x_index = x / 2;
            let x_sub_index = x % 2;
            let cell = this.buffer.get_mut(y)?.get_mut(x_index)?;

            let color = color.luma() >> 5;

            cell.0 = if x_sub_index > 0 {
                (0xF0 & cell.0) | color
            } else {
                (0x0F & cell.0) | (color << 4)
            };

            Some(())
        }

        let _ = try_set_pixel(self, point, color);
    }

    pub async fn update(&mut self, leave_on: bool) -> Result<(), super::Error> {
        self.driver.update_3b(self.buffer, leave_on).await
    }
}

impl<M: RawMutex> embedded_graphics::geometry::OriginDimensions
    for GrayscaleDisplay<'_, '_, '_, M>
{
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl<M: RawMutex> embedded_graphics::draw_target::DrawTarget for GrayscaleDisplay<'_, '_, '_, M> {
    type Color = Gray8;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();

        for row in self.buffer.as_mut_slice() {
            row.fill(ColorBits(luma | (luma << 4)));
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
