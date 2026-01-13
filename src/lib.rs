#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use esp_hal::{
    gpio::Flex,
    i2c::master::{Error as I2cError, I2c, I2cAddress},
    time::{Duration, Instant},
};

pub mod io_expander;

use io_expander::{IoExpander, PinMode as EPinMode};

const WIDTH: usize = 1200;
const HEIGHT: usize = 825;

const BUFFER_1_BIT_SIZE: usize = WIDTH * HEIGHT / 8;
pub type Buffer1Bit = [u8; BUFFER_1_BIT_SIZE];

const P_BUFFER_SIZE: usize = WIDTH * HEIGHT / 4;
pub type PixelBuffer1Bit = [u8; P_BUFFER_SIZE];

const BUFFER_3BIT_SIZE: usize = WIDTH * HEIGHT / 2;
pub type Buffer3Bit = [u8; BUFFER_3BIT_SIZE];

const POWER_SUPPLY_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x48);
const INTERNAL_IO_EXPANDER: I2cAddress = I2cAddress::SevenBit(0x20);
const EXTERNAL_IO_EXPANDER: I2cAddress = I2cAddress::SevenBit(0x21);

struct InternalIO;
struct ExternalIO;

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

const LUTW: [u8; 16] = [
    0xFF, 0xFE, 0xFB, 0xFA, 0xEF, 0xEE, 0xEB, 0xEA, 0xBF, 0xBE, 0xBB, 0xBA, 0xAF, 0xAE, 0xAB, 0xAA,
];

const LUTB: [u8; 16] = [
    0xFF, 0xFD, 0xF7, 0xF5, 0xDF, 0xDD, 0xD7, 0xD5, 0x7F, 0x7D, 0x77, 0x75, 0x5F, 0x5D, 0x57, 0x55,
];

#[allow(non_upper_case_globals)]
static pixelMaskLUT: [u8; 8] = [0x1, 0x2, 0x4, 0x8, 0x10, 0x20, 0x40, 0x80];
#[allow(non_upper_case_globals)]
static pixelMaskGLUT: [u8; 2] = [0x0F, 0xF0];

const PIN_INDICES: [u32; 8] = [4, 5, 18, 19, 23, 25, 26, 27];

const fn glut_value(z: u32) -> u32 {
    let mut value = 0;

    let mut b = 0;

    while b < 8 {
        value |= ((z >> b) & 1) << PIN_INDICES[b];

        b += 1;
    }

    value
}

static GLUT: [u32; 256 * 9] = const {
    let mut glut = [0; 256 * 9];

    let mut j = 0;

    while j < 9 {
        let mut i = 0;

        while i < 256 {
            let z = ((WAVEFORM3BIT[i & 0x07][j] << 2) | (WAVEFORM3BIT[(i >> 4) & 0x07][j])) as u32;

            glut[j * 256 + i] = glut_value(z);

            if glut[j * 256 + i]
                != ((z & 0b00000011) << 4)
                    | (((z & 0b00001100) >> 2) << 18)
                    | (((z & 0b00010000) >> 4) << 23)
                    | (((z & 0b11100000) >> 5) << 25)
            {
                panic!();
            }

            i += 1;
        }

        j += 1;
    }

    glut
};

static GLUT2: [u32; 256 * 9] = const {
    let mut glut2 = [0; 256 * 9];

    let mut j = 0;

    while j < 9 {
        let mut i = 0;

        while i < 256 {
            let z = (((WAVEFORM3BIT[i & 0x07][j] << 2) | (WAVEFORM3BIT[(i >> 4) & 0x07][j])) << 4)
                as u32;

            glut2[j * 256 + i] = glut_value(z);

            if glut2[j * 256 + i]
                != ((z & 0b00000011) << 4)
                    | (((z & 0b00001100) >> 2) << 18)
                    | (((z & 0b00010000) >> 4) << 23)
                    | (((z & 0b11100000) >> 5) << 25)
            {
                panic!();
            }

            i += 1;
        }

        j += 1;
    }

    glut2
};

static PIN_LUT: [u32; 256] = const {
    let mut pin_lut = [0; 256];

    let mut i = 0_u32;

    while i < (pin_lut.len() as u32) {
        let mut b = 0;

        while b < 8 {
            pin_lut[i as usize] |= ((i >> b) & 1) << PIN_INDICES[b];

            b += 1;
        }

        if pin_lut[i as usize]
            != ((i & 0b00000011) << 4)
                | (((i & 0b00001100) >> 2) << 18)
                | (((i & 0b00010000) >> 4) << 23)
                | (((i & 0b11100000) >> 5) << 25)
        {
            panic!();
        }

        i += 1;
    }

    pin_lut
};

fn delay_millis(millis: u32) {
    esp_hal::delay::Delay::new().delay_millis(millis);
}

fn delay_micros(micros: u32) {
    esp_hal::delay::Delay::new().delay_micros(micros);
}

enum PinMode {
    Input,
    Output,
}

fn set_pin_mode(pin: &mut esp_hal::gpio::Flex<'_>, mode: PinMode) {
    match mode {
        PinMode::Input => {
            pin.set_output_enable(false);
            pin.set_input_enable(true);
            pin.apply_input_config(&Default::default());
        }
        PinMode::Output => {
            pin.apply_output_config(&Default::default());
            pin.set_output_enable(true);
        }
    }
}

macro_rules! internal_io_pin {
    ($name:ident = $addr:ident) => {
        const $name: crate::io_expander::PinAddress = crate::io_expander::$addr;
    };
    ($name:ident = $addr:ident; $set:ident $clear:ident) => {
        internal_io_pin!($name = $addr);

        #[allow(non_snake_case)]
        fn $set(
            internal_pins: &mut IoExpander<InternalIO>,
            i2c: &mut I2c<'_, esp_hal::Blocking>,
        ) -> Result<(), I2cError> {
            internal_pins
                .with_i2c(i2c)
                .write($name, crate::io_expander::PinState::High)
        }

        #[allow(non_snake_case)]
        fn $clear(
            internal_pins: &mut IoExpander<InternalIO>,
            i2c: &mut I2c<'_, esp_hal::Blocking>,
        ) -> Result<(), I2cError> {
            internal_pins
                .with_i2c(i2c)
                .write($name, crate::io_expander::PinState::Low)
        }

        impl Display<'_> {
            #[allow(non_snake_case)]
            fn $set(&mut self) -> Result<(), I2cError> {
                $set(&mut self.internal_pins, &mut self.i2c)
            }

            #[allow(non_snake_case)]
            fn $clear(&mut self) -> Result<(), I2cError> {
                $clear(&mut self.internal_pins, &mut self.i2c)
            }
        }
    };
}

internal_io_pin!(WAKEUP = P0_3; WAKEUP_SET WAKEUP_CLEAR);
internal_io_pin!(PWRUP = P0_4; PWRUP_SET PWRUP_CLEAR);
internal_io_pin!(VCOM = P0_5; VCOM_SET VCOM_CLEAR);
internal_io_pin!(OE = P0_0; OE_SET OE_CLEAR);
internal_io_pin!(GMOD = P0_1; GMOD_SET GMOD_CLEAR);
internal_io_pin!(SPV = P0_2; SPV_SET SPV_CLEAR); // Start Pulse Vertical

internal_io_pin!(GPIO_0_ENABLE = P1_0);
internal_io_pin!(V_BAT_MOS = P1_1);
internal_io_pin!(SD_PMOS_PIN = P1_2);

macro_rules! gpio_pin_inner {
    ($name:ident, $addr:expr, $set:ident, $set_block:ident, $clear:ident, $clear_block:ident) => {
        const $name: u32 = $addr;

        impl Display<'_> {
            #[allow(dead_code, non_snake_case)]
            fn $set(&mut self) {
                self.gpio
                    .register_block()
                    .$set_block()
                    .write(|w| unsafe { w.bits($name) });
            }

            #[allow(dead_code, non_snake_case)]
            fn $clear(&mut self) {
                self.gpio
                    .register_block()
                    .$clear_block()
                    .write(|w| unsafe { w.bits($name) });
            }
        }
    };
}

macro_rules! gpio_pin {
    ($name:ident, out, $addr:expr, $set:ident, $clear:ident) => {
        gpio_pin_inner!($name, $addr, $set, out_w1ts, $clear, out_w1tc);
    };

    ($name:ident, out1, $addr:expr, $set:ident, $clear:ident) => {
        gpio_pin_inner!($name, $addr, $set, out1_w1ts, $clear, out1_w1tc);
    };
}

gpio_pin!(CL, out, 0x01, CL_SET, CL_CLEAR); // Clock Latch

gpio_pin!(CKV, out1, 0x01, CKV_SET, CKV_CLEAR); // Clock Vertical
gpio_pin!(SPH, out1, 0x02, SPH_SET, SPH_CLEAR); // Start Pulse Horizontal

gpio_pin!(LE, out, 0x04, LE_SET, LE_CLEAR); // Clock Latch

const DATA: u32 = const {
    let mut data = 0;

    let mut b = 0;

    while b < 8 {
        data |= 1 << PIN_INDICES[b];

        b += 1;
    }

    if data != 0x0E8C0030 {
        panic!();
    }

    data
};

enum CleanMode {
    /// Light
    Clean0,
    /// Dark
    Clean1,
    /// Discharge
    Clean2,
    /// Skip
    Clean3,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Power is bad")]
    PowerIsBad,
    #[error(transparent)]
    I2c(#[from] I2cError),
}

pub struct Display<'a> {
    gpio: esp_hal::peripherals::GPIO<'a>,
    pin_le: Flex<'a>,
    pin_ckv: Flex<'a>,
    pin_sph: Flex<'a>,
    pin_gpio0: Flex<'a>,
    pins_data: [Flex<'a>; 8],
    i2c: I2c<'a, esp_hal::Blocking>,
    internal_pins: IoExpander<InternalIO>,
    external_pins: IoExpander<ExternalIO>,
    buffer_1bit: &'a mut Buffer1Bit,
    partial_buffer_1bit: &'a mut Buffer1Bit,
    pixel_buffer_1bit: &'a mut PixelBuffer1Bit,
    buffer_3bit: &'a mut Buffer3Bit,
    panel_is_on: bool,
}

impl<'a> Display<'a> {
    #[allow(clippy::too_many_arguments, clippy::large_stack_frames)]
    pub fn new(
        gpio: esp_hal::peripherals::GPIO<'a>,

        gpio0: esp_hal::peripherals::GPIO0<'a>,

        gpio_le: esp_hal::peripherals::GPIO2<'a>,
        gpio_ckv: esp_hal::peripherals::GPIO32<'a>,
        gpio_sph: esp_hal::peripherals::GPIO33<'a>,

        gpio_data0: esp_hal::peripherals::GPIO4<'a>,
        gpio_data1: esp_hal::peripherals::GPIO5<'a>,
        gpio_data2: esp_hal::peripherals::GPIO18<'a>,
        gpio_data3: esp_hal::peripherals::GPIO19<'a>,
        gpio_data4: esp_hal::peripherals::GPIO23<'a>,
        gpio_data5: esp_hal::peripherals::GPIO25<'a>,
        gpio_data6: esp_hal::peripherals::GPIO26<'a>,
        gpio_data7: esp_hal::peripherals::GPIO27<'a>,

        i2c: esp_hal::peripherals::I2C0<'a>,
        i2c_sda: esp_hal::peripherals::GPIO21<'a>,
        i2c_scl: esp_hal::peripherals::GPIO22<'a>,

        buffer_1bit: &'a mut Buffer1Bit,
        partial_buffer_1bit: &'a mut Buffer1Bit,
        pixel_buffer_1bit: &'a mut PixelBuffer1Bit,

        buffer_3bit: &'a mut Buffer3Bit,
    ) -> Result<Self, Error> {
        fn output<'a>(pin: impl esp_hal::gpio::OutputPin + 'a) -> Flex<'a> {
            esp_hal::gpio::Output::new(pin, esp_hal::gpio::Level::Low, Default::default())
                .into_flex()
        }

        let mut i2c = I2c::new(i2c, Default::default())
            .unwrap()
            .with_sda(i2c_sda)
            .with_scl(i2c_scl);

        let mut internal_pins = IoExpander::<InternalIO>::new(&mut i2c, INTERNAL_IO_EXPANDER)?;
        let mut external_pins = IoExpander::<ExternalIO>::new(&mut i2c, EXTERNAL_IO_EXPANDER)?;

        let mut internal_pins_with_i2c = internal_pins.with_i2c(&mut i2c);

        internal_pins_with_i2c.set_pin_mode(V_BAT_MOS, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(VCOM, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(PWRUP, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(WAKEUP, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(GPIO_0_ENABLE, EPinMode::Output)?;
        internal_pins_with_i2c.write(GPIO_0_ENABLE, io_expander::PinState::High)?;

        Self::pmic_begin(&mut internal_pins, &mut i2c)?;

        let mut internal_pins_with_i2c = internal_pins.with_i2c(&mut i2c);

        // Set unused IO expander pins to be outputs
        internal_pins_with_i2c.set_pin_mode(io_expander::P1_3, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(io_expander::P1_4, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(io_expander::P1_5, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(io_expander::P1_6, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(io_expander::P1_7, EPinMode::Output)?;

        // // Set SPI pins to input to reduce power consumption in deep sleep
        // pinMode(12, INPUT);
        // pinMode(13, INPUT);
        // pinMode(14, INPUT);
        // pinMode(15, INPUT);

        // And also disable uSD card supply
        internal_pins_with_i2c.set_pin_mode(SD_PMOS_PIN, EPinMode::Input)?;

        let pin_gpio0 = output(gpio0);

        let pin_le = output(gpio_le);
        let pin_ckv = output(gpio_ckv);
        let pin_sph = output(gpio_sph);
        internal_pins_with_i2c.set_pin_mode(OE, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(GMOD, EPinMode::Output)?;
        internal_pins_with_i2c.set_pin_mode(SPV, EPinMode::Output)?;

        let pins_data = [
            output(gpio_data0),
            output(gpio_data1),
            output(gpio_data2),
            output(gpio_data3),
            output(gpio_data4),
            output(gpio_data5),
            output(gpio_data6),
            output(gpio_data7),
        ];

        let mut external_pins_with_i2c = external_pins.with_i2c(&mut i2c);

        for pin in io_expander::ALL_PINS {
            external_pins_with_i2c.set_pin_mode(pin, EPinMode::Output)?;
        }

        buffer_1bit.fill(0);
        partial_buffer_1bit.fill(0);
        pixel_buffer_1bit.fill(0);
        buffer_3bit.fill(255);

        Ok(Self {
            gpio,
            pin_le,
            pin_ckv,
            pin_sph,
            pin_gpio0,
            pins_data,
            i2c,
            internal_pins,
            external_pins,
            buffer_3bit,
            buffer_1bit,
            partial_buffer_1bit,
            pixel_buffer_1bit,
            panel_is_on: false,
        })
    }
}

impl Display<'_> {
    fn out_w1ts(&mut self, data: u32) {
        self.gpio
            .register_block()
            .out_w1ts()
            .write(|w| unsafe { w.bits(data) });
    }

    fn out_w1tc(&mut self, data: u32) {
        self.gpio
            .register_block()
            .out_w1tc()
            .write(|w| unsafe { w.bits(data) });
    }
}

impl Display<'_> {
    fn set_pixel_bw(&mut self, x0: usize, y0: usize, color: u8) {
        let x = x0 >> 3;
        let x_sub = x0 & 7;

        let pixel = &mut self.partial_buffer_1bit[((WIDTH / 8) * y0) + x];

        *pixel = (!pixelMaskLUT[x_sub] & *pixel) | if color == 0 { pixelMaskLUT[x_sub] } else { 0 };
    }

    fn set_pixel_g8(&mut self, x0: usize, y0: usize, color: u8) {
        let color = color & 7;
        let x = x0 >> 1;
        let x_sub = x0 & 1;
        let pixel = &mut self.buffer_3bit[(WIDTH >> 1) * y0 + x];
        *pixel = (pixelMaskGLUT[x_sub] & *pixel) | (if x_sub > 0 { color } else { color << 4 });
    }

    fn vscan_start(&mut self) -> Result<(), I2cError> {
        self.CKV_SET();
        delay_micros(7);
        self.SPV_CLEAR()?;
        delay_micros(10);
        self.CKV_CLEAR();
        delay_micros(0);
        self.CKV_SET();
        delay_micros(8);
        self.SPV_SET()?;
        delay_micros(10);
        self.CKV_CLEAR();
        delay_micros(0);
        self.CKV_SET();
        delay_micros(18);
        self.CKV_CLEAR();
        delay_micros(0);
        self.CKV_SET();
        delay_micros(18);
        self.CKV_CLEAR();
        delay_micros(0);
        self.CKV_SET();

        Ok(())
    }

    fn vscan_end(&mut self) {
        self.CKV_CLEAR();
        self.LE_SET();
        self.LE_CLEAR();
        delay_micros(0);
    }

    pub fn clear_display(&mut self) {
        self.partial_buffer_1bit.fill(0);
        self.buffer_3bit.fill(255);
    }

    fn display_1b(&mut self, leave_on: bool) -> Result<(), Error> {
        self.buffer_1bit.copy_from_slice(self.partial_buffer_1bit);

        self.eink_on()?;

        self.clean(CleanMode::Clean0, 1)?;
        self.clean(CleanMode::Clean1, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean0, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean1, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean0, 10)?;

        for _ in 0..5 {
            let mut position = HEIGHT * WIDTH / 8;

            self.vscan_start()?;

            for _ in 0..HEIGHT {
                position -= 1;

                let dram = self.buffer_1bit[position] as usize;

                let data = LUTB[(dram >> 4) & 0x0F] as usize;
                self.hscan_start(PIN_LUT[data]);

                let data = LUTB[dram & 0x0F] as usize;
                self.out_w1ts(PIN_LUT[data] | CL);
                self.out_w1tc(DATA | CL);

                for _ in 0..((WIDTH / 8) - 1) {
                    position -= 1;

                    let dram = self.buffer_1bit[position] as usize;

                    let data = LUTB[(dram >> 4) & 0x0F] as usize;
                    self.out_w1ts(PIN_LUT[data] | CL);
                    self.out_w1tc(DATA | CL);

                    let data = LUTB[dram & 0x0F] as usize;
                    self.out_w1ts(PIN_LUT[data] | CL);
                    self.out_w1tc(DATA | CL);
                }

                self.out_w1ts(CL);
                self.out_w1tc(DATA | CL);
                self.vscan_end();
            }

            delay_micros(230);
        }

        self.clean(CleanMode::Clean2, 2)?;
        self.clean(CleanMode::Clean3, 1)?;

        self.vscan_start()?;

        if !leave_on {
            self.eink_off()?;
        }

        Ok(())
    }

    fn partial_update(&mut self, leave_on: bool) -> Result<(), Error> {
        let mut position = WIDTH * HEIGHT / 8;
        let mut n = WIDTH * HEIGHT / 4;

        for _ in 0..HEIGHT {
            for _ in 0..(WIDTH / 8) {
                position -= 1;

                let diffw =
                    (self.buffer_1bit[position] & !self.partial_buffer_1bit[position]) as usize;
                let diffb =
                    (!self.buffer_1bit[position] & self.partial_buffer_1bit[position]) as usize;

                n -= 1;
                self.pixel_buffer_1bit[n] = LUTW[diffw >> 4] & LUTB[diffb >> 4];
                n -= 1;
                self.pixel_buffer_1bit[n] = LUTW[diffw & 0x0F] & LUTB[diffb & 0x0F];
            }
        }

        self.eink_on()?;

        for _ in 0..5 {
            self.vscan_start()?;

            let mut n = WIDTH * HEIGHT / 4;

            for _ in 0..HEIGHT {
                n -= 1;

                let data = self.pixel_buffer_1bit[n] as usize;

                self.hscan_start(PIN_LUT[data]);

                for _ in 0..((WIDTH / 4) - 1) {
                    n -= 1;

                    let data = self.pixel_buffer_1bit[n] as usize;

                    self.out_w1ts(PIN_LUT[data] | CL);
                    self.out_w1tc(DATA | CL);
                }

                self.out_w1ts(CL);
                self.out_w1tc(DATA | CL);

                self.vscan_end();
            }

            delay_micros(230);
        }

        self.clean(CleanMode::Clean2, 2)?;
        self.clean(CleanMode::Clean3, 1)?;
        self.vscan_start()?;

        if !leave_on {
            self.eink_off()?;
        }

        self.buffer_1bit.copy_from_slice(self.partial_buffer_1bit);

        Ok(())
    }

    pub fn display_3b(&mut self, leave_on: bool) -> Result<(), Error> {
        self.eink_on()?;

        self.clean(CleanMode::Clean1, 1)?;
        self.clean(CleanMode::Clean0, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean1, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean0, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean1, 10)?;

        for k in 0..9 {
            let mut dp = self.buffer_3bit.as_ptr_range().end;

            let mut dp = || unsafe {
                dp = dp.sub(1);

                usize::from(*dp)
            };

            let mut t = || {
                let t2 = GLUT2[k * 256 + dp()];
                let t1 = GLUT[k * 256 + dp()];

                t2 | t1
            };

            self.vscan_start()?;

            for _ in 0..HEIGHT {
                self.hscan_start(t());

                self.out_w1ts(t() | CL);
                self.out_w1tc(DATA | CL);

                for _ in 0..((WIDTH / 8) - 1) {
                    self.out_w1ts(t() | CL);
                    self.out_w1tc(DATA | CL);

                    self.out_w1ts(t() | CL);
                    self.out_w1tc(DATA | CL);
                }

                self.out_w1ts(CL);
                self.out_w1tc(DATA | CL);

                self.vscan_end();
            }

            delay_micros(230);
        }

        self.clean(CleanMode::Clean3, 1)?;
        self.vscan_start()?;

        if !leave_on {
            self.eink_off()?;
        }

        Ok(())
    }

    fn eink_on(&mut self) -> Result<(), Error> {
        if self.panel_is_on {
            return Ok(());
        }

        self.WAKEUP_SET()?;
        delay_millis(5);

        // Enable all rails
        self.i2c.write(POWER_SUPPLY_ADDRESS, &[0x01, 0b00100000])?;

        // Modify power up sequence.
        self.i2c.write(POWER_SUPPLY_ADDRESS, &[0x09, 0b11100100])?;

        // Modify power down sequence  (VEE and VNEG are swapped)
        self.i2c.write(POWER_SUPPLY_ADDRESS, &[0x0b, 0b00011011])?;

        self.pins_as_outputs()?;
        self.LE_CLEAR();
        self.CL_CLEAR();
        self.SPH_SET();
        self.GMOD_SET()?;
        self.SPV_SET()?;
        self.CKV_CLEAR();
        self.OE_CLEAR()?;
        self.PWRUP_SET()?;

        self.panel_is_on = true;

        let start_time = Instant::now();

        loop {
            delay_millis(1);

            if self.power_is_good()? {
                break;
            }

            if start_time.elapsed() > Duration::from_millis(250) {
                self.eink_off()?;

                return Err(Error::PowerIsBad);
            }
        }

        self.VCOM_SET()?;
        self.OE_SET()?;

        Ok(())
    }

    pub fn eink_off(&mut self) -> Result<(), Error> {
        if !self.panel_is_on {
            return Ok(());
        }

        self.VCOM_CLEAR()?;
        self.OE_CLEAR()?;
        self.GMOD_CLEAR()?;
        self.gpio
            .register_block()
            .out()
            .modify(|r, w| unsafe { w.bits(r.bits() & !(DATA | LE | CL)) });
        self.CKV_CLEAR();
        self.SPH_CLEAR();
        self.SPV_CLEAR()?;
        self.PWRUP_CLEAR()?;

        let start_time = Instant::now();

        loop {
            delay_millis(1);

            if self.read_power_good()? == 0 {
                break;
            }

            if start_time.elapsed() > Duration::from_millis(250) {
                return Err(Error::PowerIsBad);
            }
        }

        self.WAKEUP_CLEAR()?; // Disable 3V3 Switch for ePaper.
        self.i2c.write(POWER_SUPPLY_ADDRESS, &[0x01, 0b00000000])?;
        self.pins_z_state()?;
        self.panel_is_on = false;

        Ok(())
    }

    fn pmic_begin(
        internal_pins: &mut IoExpander<InternalIO>,
        i2c: &mut I2c<'_, esp_hal::Blocking>,
    ) -> Result<(), I2cError> {
        WAKEUP_SET(internal_pins, i2c)?;
        delay_millis(1);
        i2c.write(
            POWER_SUPPLY_ADDRESS,
            &[
                0x09,       // Command
                0b00011011, // Power up seq.
                0b00000000, // Power up delay (3mS per rail)
                0b00011011, // Power down seq.
                0b00000000, // Power down delay (6mS per rail)
            ],
        )?;
        delay_millis(1);
        WAKEUP_CLEAR(internal_pins, i2c)?;

        Ok(())
    }

    fn pins_as_outputs(&mut self) -> Result<(), I2cError> {
        let mut internal_pins = self.internal_pins.with_i2c(&mut self.i2c);

        set_pin_mode(&mut self.pin_le, PinMode::Output);
        set_pin_mode(&mut self.pin_ckv, PinMode::Output);
        set_pin_mode(&mut self.pin_sph, PinMode::Output);

        internal_pins.set_pin_mode(OE, EPinMode::Output)?;
        internal_pins.set_pin_mode(GMOD, EPinMode::Output)?;
        internal_pins.set_pin_mode(SPV, EPinMode::Output)?;

        set_pin_mode(&mut self.pin_gpio0, PinMode::Output);

        for pin_data in &mut self.pins_data {
            set_pin_mode(pin_data, PinMode::Output);
        }

        Ok(())
    }

    fn read_power_good(&mut self) -> Result<u8, I2cError> {
        let mut power_good = 0;

        self.i2c.write_read(
            POWER_SUPPLY_ADDRESS,
            &[0x0F],
            core::slice::from_mut(&mut power_good),
        )?;

        Ok(power_good)
    }

    fn power_is_good(&mut self) -> Result<bool, I2cError> {
        Ok(self.read_power_good()? == 0b11111010)
    }

    fn pins_z_state(&mut self) -> Result<(), I2cError> {
        let mut internal_pins = self.internal_pins.with_i2c(&mut self.i2c);

        set_pin_mode(&mut self.pin_le, PinMode::Input);
        set_pin_mode(&mut self.pin_ckv, PinMode::Input);
        set_pin_mode(&mut self.pin_sph, PinMode::Input);

        internal_pins.set_pin_mode(OE, EPinMode::Input)?;
        internal_pins.set_pin_mode(GMOD, EPinMode::Input)?;
        internal_pins.set_pin_mode(SPV, EPinMode::Input)?;

        set_pin_mode(&mut self.pin_gpio0, PinMode::Input);

        for pin_data in &mut self.pins_data {
            set_pin_mode(pin_data, PinMode::Input);
        }

        Ok(())
    }

    fn clean(&mut self, mode: CleanMode, repititions: usize) -> Result<(), Error> {
        self.eink_on()?;

        let data = match mode {
            CleanMode::Clean0 => 0b10101010,
            CleanMode::Clean1 => 0b01010101,
            CleanMode::Clean2 => 0b00000000,
            CleanMode::Clean3 => 0b11111111,
        };

        let send = PIN_LUT[data];

        for _ in 0..repititions {
            self.vscan_start()?;

            for _ in 0..HEIGHT {
                self.hscan_start(send);

                self.out_w1ts(send | CL);
                self.out_w1tc(CL);

                for _ in 0..((WIDTH / 8) - 1) {
                    self.out_w1ts(CL);
                    self.out_w1tc(CL);
                    self.out_w1ts(CL);
                    self.out_w1tc(CL);
                }

                self.out_w1ts(CL);
                self.out_w1tc(CL);

                self.vscan_end();
            }

            delay_micros(230);
        }

        Ok(())
    }

    fn hscan_start(&mut self, data: u32) {
        self.SPH_CLEAR();

        self.out_w1ts(data | CL);
        self.out_w1tc(DATA | CL);

        self.SPH_SET();
        self.CKV_SET();
    }
}

pub struct Display1b<'a, 'b> {
    display: &'b mut Display<'a>,
}

impl Display1b<'_, '_> {
    pub fn display(&mut self, leave_on: bool) -> Result<(), Error> {
        self.display.display_1b(leave_on)
    }

    pub fn partial_update(&mut self, leave_on: bool) -> Result<(), Error> {
        self.display.partial_update(leave_on)
    }
}

impl embedded_graphics::geometry::OriginDimensions for Display1b<'_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for Display1b<'_, '_> {
    type Color = embedded_graphics::pixelcolor::Gray2;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        use embedded_graphics::prelude::GrayColor;

        for embedded_graphics::Pixel(embedded_graphics::geometry::Point { x, y }, color) in pixels {
            fn convert(p: i32, range: usize) -> Option<usize> {
                usize::try_from(p).ok().filter(|&p| p < range)
            }

            let Some(x) = convert(x, WIDTH) else {
                continue;
            };

            let Some(y) = convert(y, HEIGHT) else {
                continue;
            };

            self.display.set_pixel_bw(x, y, color.luma());
        }

        Ok(())
    }
}

impl<'a> Display<'a> {
    pub fn drawable_1b<'b>(&'b mut self) -> Display1b<'a, 'b> {
        Display1b { display: self }
    }
}

pub struct Display3b<'a, 'b> {
    display: &'b mut Display<'a>,
}

impl Display3b<'_, '_> {
    pub fn display(&mut self, leave_on: bool) -> Result<(), Error> {
        self.display.display_3b(leave_on)
    }
}

impl embedded_graphics::geometry::OriginDimensions for Display3b<'_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for Display3b<'_, '_> {
    type Color = embedded_graphics::pixelcolor::Gray8;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        use embedded_graphics::pixelcolor::GrayColor;

        for embedded_graphics::Pixel(embedded_graphics::geometry::Point { x, y }, color) in pixels {
            fn convert(p: i32, range: usize) -> Option<usize> {
                usize::try_from(p).ok().filter(|&p| p < range)
            }

            let Some(x) = convert(x, WIDTH) else {
                continue;
            };

            let Some(y) = convert(y, HEIGHT) else {
                continue;
            };

            self.display.set_pixel_g8(x, y, color.luma() >> 5);
        }

        Ok(())
    }
}

impl<'a> Display<'a> {
    pub fn drawable_3b<'b>(&'b mut self) -> Display3b<'a, 'b> {
        Display3b { display: self }
    }
}
