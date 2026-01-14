#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use embedded_graphics::{
    geometry::Point,
    pixelcolor::{Gray2, Gray8},
    prelude::GrayColor,
};
use esp_hal::{
    gpio::Flex,
    i2c::master::{Error as I2cError, I2c, I2cAddress},
    time::{Duration, Instant},
};

pub mod io_expander;

use io_expander::{IoExpander, PinMode as EPinMode};

const WIDTH: usize = 1200;
const HEIGHT: usize = 825;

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

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct DataBits(u8);

impl core::ops::Not for DataBits {
    type Output = Self;

    fn not(self) -> Self::Output {
        Self(!self.0)
    }
}

impl core::ops::BitAnd for DataBits {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl DataBits {
    fn set_bit(&mut self, bit: usize) {
        self.0 |= 1 << bit;
    }

    fn clear_bit(&mut self, bit: usize) {
        self.0 &= !(1 << bit);
    }
}

struct Nibble(u8);

impl DataBits {
    fn split(self) -> [Nibble; 2] {
        [Nibble(self.0 & 0x0F), Nibble((self.0 >> 4) & 0x0F)]
    }
}

/// 0b0000wxyz to 0b0w0x0y0z
const fn spread_bits(v: u8) -> u8 {
    let v = (v | (v << 2)) & 0x33;
    (v | (v << 1)) & 0x55
}

const fn white_lut(Nibble(diffw): Nibble) -> DataBits {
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

    DataBits(LUTW[(diffw & 0x0F) as usize])
}

const fn black_lut(Nibble(diffb): Nibble) -> DataBits {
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

    DataBits(LUTB[(diffb & 0x0F) as usize])
}

const PIN_INDICES: [u32; 8] = [4, 5, 18, 19, 23, 25, 26, 27];

static GLUT: [[(u32, u32); 128]; 9] = const {
    const fn glut_value(z: u32) -> u32 {
        let mut value = 0;

        let mut b = 0;

        while b < 8 {
            value |= ((z >> b) & 1) << PIN_INDICES[b];

            b += 1;
        }

        value
    }

    let mut glut = [[(0, 0); 128]; 9];

    let mut j = 0;

    while j < glut.len() {
        let mut i = 0;

        let row = &mut glut[j];

        while i < row.len() {
            let z0 = ((WAVEFORM3BIT[i & 0x07][j] << 2) | (WAVEFORM3BIT[(i >> 4) & 0x07][j])) as u32;
            let z1 = z0 << 4;

            row[i] = (glut_value(z0), glut_value(z1));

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

    glut
};

const fn pin_lut(DataBits(data_bits): DataBits) -> u32 {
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

    PIN_LUT[data_bits as usize]
}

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

        impl Driver<'_> {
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

        impl Driver<'_> {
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

pub struct Driver<'a> {
    gpio: esp_hal::peripherals::GPIO<'a>,
    pin_le: Flex<'a>,
    pin_ckv: Flex<'a>,
    pin_sph: Flex<'a>,
    pin_gpio0: Flex<'a>,
    pins_data: [Flex<'a>; 8],
    i2c: I2c<'a, esp_hal::Blocking>,
    internal_pins: IoExpander<InternalIO>,
    external_pins: IoExpander<ExternalIO>,
    panel_is_on: bool,
}

impl<'a> Driver<'a> {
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

        {
            WAKEUP_SET(&mut internal_pins, &mut i2c)?;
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
            WAKEUP_CLEAR(&mut internal_pins, &mut i2c)?;
        }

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

        // buffer_1bit.fill(0);
        // partial_buffer_1bit.fill(0);
        // pixel_buffer_1bit.fill(0);
        // buffer_3bit.fill(255);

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
            panel_is_on: false,
        })
    }
}

impl Driver<'_> {
    fn out_w1t(&mut self, set_pins: u32, clear_pins: u32) {
        self.gpio
            .register_block()
            .out_w1ts()
            .write(|w| unsafe { w.bits(set_pins) });

        self.gpio
            .register_block()
            .out_w1tc()
            .write(|w| unsafe { w.bits(clear_pins) });
    }

    fn out_data_pins(&mut self, data_pins: u32) {
        self.out_w1t(data_pins | CL, DATA | CL);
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

    fn hscan_start(&mut self, data_pins: u32) {
        self.SPH_CLEAR();

        self.out_data_pins(data_pins);

        self.SPH_SET();
        self.CKV_SET();
    }

    fn hscan_end(&mut self) {
        self.CKV_CLEAR();
        self.LE_SET();
        self.LE_CLEAR();
        delay_micros(0);
    }

    fn clean(&mut self, mode: CleanMode, repititions: usize) -> Result<(), Error> {
        self.eink_on()?;

        let data = DataBits(match mode {
            CleanMode::Clean0 => 0b10101010,
            CleanMode::Clean1 => 0b01010101,
            CleanMode::Clean2 => 0b00000000,
            CleanMode::Clean3 => 0b11111111,
        });

        for _ in 0..repititions {
            self.vscan_start()?;

            for _ in 0..HEIGHT {
                self.hscan_start(pin_lut(data));
                self.out_w1t(pin_lut(data) | CL, CL);

                for _ in 0..((WIDTH / 8) - 1) {
                    self.out_w1t(CL, CL);
                    self.out_w1t(CL, CL);
                }

                self.out_w1t(CL, CL);
                self.hscan_end();
            }

            delay_micros(230);
        }

        Ok(())
    }

    fn update_1b(
        &mut self,
        buffer: &[[DataBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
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
            self.vscan_start()?;

            for &[ref row @ .., last] in buffer.iter().rev() {
                {
                    let [last0, last1] = last.split();

                    self.hscan_start(pin_lut(black_lut(last1)));
                    self.out_data_pins(pin_lut(black_lut(last0)));
                }

                for [diffb0, diffb1] in row.iter().rev().copied().map(DataBits::split) {
                    self.out_data_pins(pin_lut(black_lut(diffb1)));
                    self.out_data_pins(pin_lut(black_lut(diffb0)));
                }

                self.out_data_pins(0);
                self.hscan_end();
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

    fn partial_update(
        &mut self,
        buffer_changes: &[[[DataBits; 2]; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
        self.eink_on()?;

        for _ in 0..5 {
            self.vscan_start()?;

            for &[ref row @ .., last_data_bits] in buffer_changes.iter().rev() {
                {
                    let [last_data_bits0, last_data_bits1] = last_data_bits;

                    self.hscan_start(pin_lut(last_data_bits1));
                    self.out_data_pins(pin_lut(last_data_bits0));
                }

                for &[data_bits0, data_bits1] in row.iter().rev() {
                    self.out_data_pins(pin_lut(data_bits1));
                    self.out_data_pins(pin_lut(data_bits0));
                }

                self.out_data_pins(0);
                self.hscan_end();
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

    fn update_3b(
        &mut self,
        buffer: &[[u8; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
        self.eink_on()?;

        self.clean(CleanMode::Clean1, 1)?;
        self.clean(CleanMode::Clean0, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean1, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean0, 10)?;
        self.clean(CleanMode::Clean2, 1)?;
        self.clean(CleanMode::Clean1, 10)?;

        for glut_row in &GLUT {
            let glut_one = |n: u8| glut_row[usize::from(n & 0b01111111)];
            let glut = |&n0, &n1| glut_one(n0).0 | glut_one(n1).1;

            self.vscan_start()?;

            for [row @ .., last0, last1] in buffer.iter().rev() {
                self.hscan_start(glut(last0, last1));

                for [data0, data1] in row.as_chunks().0.iter().rev() {
                    self.out_data_pins(glut(data0, data1));
                }

                self.out_data_pins(0);
                self.hscan_end();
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
}

#[derive(Debug, thiserror::Error)]
#[error("Out of Space")]
pub struct OutOfSpaceError;

fn convert_point(Point { x, y }: Point) -> Option<(usize, usize)> {
    fn convert(p: i32, range: usize) -> Option<usize> {
        usize::try_from(p).ok().filter(|&p| p < range)
    }

    Some((convert(x, WIDTH)?, convert(y, HEIGHT)?))
}

const BLACK_AND_WHITE_BUFFER_ROW_SIZE: usize = WIDTH / 8;
const BLACK_AND_WHITE_BUFFER_SIZE: usize = BLACK_AND_WHITE_BUFFER_ROW_SIZE * HEIGHT;
const BLACK_AND_WHITE_CHANGES_BUFFER_SIZE: usize = 2 * BLACK_AND_WHITE_BUFFER_ROW_SIZE * HEIGHT;

pub struct BlackAndWhiteBuffer<'a> {
    buffer_current: &'a mut [[DataBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[DataBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[[DataBits; 2]; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> BlackAndWhiteBuffer<'a> {
    pub fn new(
        buffer_current: &'a mut [u8; BLACK_AND_WHITE_BUFFER_SIZE],
        buffer_new: &'a mut [u8; BLACK_AND_WHITE_BUFFER_SIZE],
        buffer_changes: &'a mut [u8; BLACK_AND_WHITE_CHANGES_BUFFER_SIZE],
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

pub struct BlackAndWhiteDisplay<'a, 'b> {
    driver: &'a mut Driver<'b>,
    buffer_current: &'a mut [[DataBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[DataBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[[DataBits; 2]; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b> BlackAndWhiteDisplay<'a, 'b> {
    pub fn new<'c: 'a>(
        driver: &'a mut Driver<'b>,
        BlackAndWhiteBuffer {
            buffer_current,
            buffer_new,
            buffer_changes,
        }: &'c mut BlackAndWhiteBuffer<'a>,
    ) -> Self {
        Self {
            driver,
            buffer_current,
            buffer_new,
            buffer_changes,
        }
    }
}

impl BlackAndWhiteDisplay<'_, '_> {
    pub fn set_pixel(&mut self, point: Point, color: Gray2) {
        let Some((x, y)) = convert_point(point) else {
            return;
        };

        let x_index = x / 8;
        let x_subindex = x % 8;

        let cell = &mut self.buffer_new[y][x_index];

        if color == Gray2::BLACK {
            cell.set_bit(x_subindex);
        } else {
            cell.clear_bit(x_subindex);
        }
    }

    pub fn update(&mut self, leave_on: bool) -> Result<(), Error> {
        self.buffer_current.copy_from_slice(self.buffer_new);

        self.driver.update_1b(self.buffer_current, leave_on)
    }

    pub fn partial_update(&mut self, leave_on: bool) -> Result<(), Error> {
        for ((&current, &new), [changes0, changes1]) in self
            .buffer_current
            .iter()
            .flatten()
            .zip(self.buffer_new.iter().flatten())
            .zip(self.buffer_changes.iter_mut().flatten())
        {
            let [diffw0, diffw1] = (!new & current).split();
            let [diffb0, diffb1] = (new & !current).split();

            *changes0 = white_lut(diffw0) & black_lut(diffb0);
            *changes1 = white_lut(diffw1) & black_lut(diffb1);
        }

        self.driver.partial_update(self.buffer_changes, leave_on)?;

        self.buffer_current.copy_from_slice(self.buffer_new);

        Ok(())
    }
}

impl embedded_graphics::geometry::OriginDimensions for BlackAndWhiteDisplay<'_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for BlackAndWhiteDisplay<'_, '_> {
    type Color = Gray2;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        for row in self.buffer_new.as_mut_slice() {
            row.fill(DataBits(if color.luma() > 0 { 0 } else { 255 }));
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

const GRAYSCALE_BUFFER_ROW_SIZE: usize = WIDTH / 2;
const GRAYSCALE_BUFFER_SIZE: usize = GRAYSCALE_BUFFER_ROW_SIZE * HEIGHT;

pub struct GrayscaleBuffer<'a> {
    buffer: &'a mut [[u8; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> GrayscaleBuffer<'a> {
    pub fn new(buffer: &'a mut [u8; GRAYSCALE_BUFFER_SIZE]) -> Self {
        buffer.fill(255);

        let buffer = zerocopy::transmute_mut!(buffer);

        Self { buffer }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Option<(Self, &'a mut [u8])> {
        let (buffer, rest) = buffer.split_first_chunk_mut()?;

        Some((Self::new(buffer), rest))
    }
}

pub struct GrayscaleDisplay<'a, 'b> {
    driver: &'a mut Driver<'b>,
    buffer: &'a mut [[u8; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b> GrayscaleDisplay<'a, 'b> {
    pub fn new<'c: 'a>(
        driver: &'a mut Driver<'b>,
        GrayscaleBuffer { buffer }: &'c mut GrayscaleBuffer<'a>,
    ) -> Self {
        Self { driver, buffer }
    }
}

impl GrayscaleDisplay<'_, '_> {
    pub fn set_pixel(&mut self, point: Point, color: Gray8) {
        let Some((x, y)) = convert_point(point) else {
            return;
        };

        let color = color.luma() >> 5;

        let x_index = x >> 1;
        let x_sub_index = x & 1;
        let cell = &mut self.buffer[y][x_index];

        *cell = if x_sub_index > 0 {
            (0xF0 & *cell) | color
        } else {
            (0x0F & *cell) | (color << 4)
        };
    }

    pub fn update(&mut self, leave_on: bool) -> Result<(), Error> {
        self.driver.update_3b(self.buffer, leave_on)
    }
}

impl embedded_graphics::geometry::OriginDimensions for GrayscaleDisplay<'_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for GrayscaleDisplay<'_, '_> {
    type Color = Gray8;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();

        for row in self.buffer.as_mut_slice() {
            row.fill(0b10001000 | luma | (luma << 4));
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
