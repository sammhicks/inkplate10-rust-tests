#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
// #![deny(clippy::large_stack_frames)]

use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_time::{Duration, Instant};
use embedded_graphics::{
    geometry::Point,
    pixelcolor::{Gray2, Gray8},
    prelude::GrayColor,
};
use esp_hal::{
    gpio::Flex,
    i2c::master::{Error as I2cError, I2c, I2cAddress},
};

pub mod io_expander;

const WIDTH: usize = 1200;
const HEIGHT: usize = 825;

const POWER_SUPPLY_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x48);
const IO_EXPANDER_1_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x20);
const IO_EXPANDER_2_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x21);

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct BlackAndWhiteColorBits(u8);

impl BlackAndWhiteColorBits {
    fn set_bit(&mut self, bit: usize) {
        self.0 |= 1 << bit;
    }

    fn clear_bit(&mut self, bit: usize) {
        self.0 &= !(1 << bit);
    }
}

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct BlackAndWhiteChanges([u8; 2]);

impl core::ops::BitAnd for BlackAndWhiteChanges {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self((u16::from_ne_bytes(self.0) & u16::from_ne_bytes(rhs.0)).to_ne_bytes())
    }
}

impl BlackAndWhiteChanges {
    fn lookup_pins(self) -> [PinSet<0>; 2] {
        let Self([d0, d1]) = self;

        [pin_lut(DataBits8(d0)), pin_lut(DataBits8(d1))]
    }
}

#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct GreyscaleColorBits(u8);

/// A bitset of the values D0 to D7 (NOT their pin addresses)
#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct DataBits8(u8);

/// 0b0000wxyz to 0b0w0x0y0z
const fn spread_bits(v: u8) -> u8 {
    let v = (v | (v << 2)) & 0x33;
    (v | (v << 1)) & 0x55
}

const fn read_from_lookup_table(
    lut: &[u8; 16],
    BlackAndWhiteColorBits(value): BlackAndWhiteColorBits,
) -> BlackAndWhiteChanges {
    let value0 = (value & 0x0F) as usize;
    let value1 = ((value >> 4) & 0x0F) as usize;

    BlackAndWhiteChanges([lut[value0], lut[value1]])
}

const fn white_lut(diffw: BlackAndWhiteColorBits) -> BlackAndWhiteChanges {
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

const fn black_lut(diffb: BlackAndWhiteColorBits) -> BlackAndWhiteChanges {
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

const DATA_PIN_INDEXES: [u32; 8] = [4, 5, 18, 19, 23, 25, 26, 27];

static GLUT: [[(u32, u32); 128]; 9] = const {
    const fn glut_value(z: u32) -> u32 {
        let mut value = 0;

        let mut b = 0;

        while b < 8 {
            value |= ((z >> b) & 1) << DATA_PIN_INDEXES[b];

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

struct PinSet<const REGISTER: u8>(u32);

impl<const REGISTER: u8> PinSet<REGISTER> {
    const EMPTY: Self = Self(0);
}

impl<const REGISTER: u8> core::ops::BitOr for PinSet<REGISTER> {
    type Output = Self;

    fn bitor(self, Self(rhs): Self) -> Self::Output {
        Self(self.0 | rhs)
    }
}

const fn pin_lut(DataBits8(data_bits): DataBits8) -> PinSet<0> {
    static PIN_LUT: [u32; 256] = const {
        let mut pin_lut = [0; 256];

        let mut i = 0_u32;

        while i < (pin_lut.len() as u32) {
            let mut b = 0;

            while b < 8 {
                pin_lut[i as usize] |= ((i >> b) & 1) << DATA_PIN_INDEXES[b];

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

    PinSet(PIN_LUT[data_bits as usize])
}

async fn delay_millis(millis: u64) {
    embassy_time::Timer::after_millis(millis).await;
}

async fn delay_micros(micros: u64) {
    embassy_time::Timer::after_micros(micros).await;
}

struct OutputPin<'a> {
    pin: Flex<'a>,
}

impl<'a> OutputPin<'a> {
    fn new(pin: impl esp_hal::gpio::OutputPin + 'a) -> Self {
        Self {
            pin: esp_hal::gpio::Output::new(pin, esp_hal::gpio::Level::Low, Default::default())
                .into_flex(),
        }
    }

    fn new_disabled(pin: impl esp_hal::gpio::OutputPin + 'a) -> Self {
        let mut pin = Self::new(pin);
        pin.disable();
        pin
    }

    fn enable(&mut self) {
        self.pin.set_output_enable(true);
    }

    fn disable(&mut self) {
        self.pin.set_output_enable(false);
    }

    fn set(&mut self) {
        self.pin.set_high();
    }

    fn clear(&mut self) {
        self.pin.set_low();
    }
}

macro_rules! gpio_pin_address {
    ($name:ident $block:literal $addr:expr) => {
        const $name: PinSet<$block> = PinSet($addr);
    };
}

macro_rules! io_expander_pin {
    ($name:ident = $expander_id:literal $addr:ident) => {
        const $name: crate::io_expander::IoExpanderPinAddress<$expander_id> =
            crate::io_expander::$addr.in_io_expander::<$expander_id>();
    };
    (pub $name:ident = $expander_id:literal $addr:ident) => {
        pub const $name: crate::io_expander::IoExpanderPinAddress<$expander_id> =
            crate::io_expander::$addr.in_io_expander::<$expander_id>();
    };
}

// Panel Pins
gpio_pin_address!(CL 0 0x01); // Clock Source Driver (via Clock MOSFET)
gpio_pin_address!(LE 0 0x04); // Latch Enable Source Driver
io_expander_pin!(OE = 1 P0_0); // Output Enable Source Driver
io_expander_pin!(GMODE = 1 P0_1); // Output Mode Selection Gate Driver
io_expander_pin!(SPV = 1 P0_2); // Start Pulse Gate Driver

// Power Supply Pine
io_expander_pin!(WAKEUP = 1 P0_3); // Wake Up
io_expander_pin!(PWRUP = 1 P0_4); // Power-up Enable
io_expander_pin!(VCOM_CTRL = 1 P0_5); // Enable VCOM Amplifier

// Other Pins
io_expander_pin!(CL_ENABLE = 1 P1_0); // Enable Clock MOSFET
io_expander_pin!(V_BAT_ENABLE = 1 P1_1); // Enable Battery Voltage Measurement MOSFET
io_expander_pin!(SD_ENABLE = 1 P1_2); // Enable SD Card MOSFET

io_expander_pin!(pub EXP_1_P1_3 = 1 P1_3);
io_expander_pin!(pub EXP_1_P1_4 = 1 P1_4);
io_expander_pin!(pub EXP_1_P1_5 = 1 P1_5);
io_expander_pin!(pub EXP_1_P1_6 = 1 P1_6);
io_expander_pin!(pub EXP_1_P1_7 = 1 P1_7);

io_expander_pin!(pub EXP_2_P0_0 = 2 P0_0);
io_expander_pin!(pub EXP_2_P0_1 = 2 P0_1);
io_expander_pin!(pub EXP_2_P0_2 = 2 P0_2);
io_expander_pin!(pub EXP_2_P0_3 = 2 P0_3);
io_expander_pin!(pub EXP_2_P0_4 = 2 P0_4);
io_expander_pin!(pub EXP_2_P0_5 = 2 P0_5);
io_expander_pin!(pub EXP_2_P0_6 = 2 P0_6);
io_expander_pin!(pub EXP_2_P0_7 = 2 P0_7);

io_expander_pin!(pub EXP_2_P1_0 = 2 P1_0);
io_expander_pin!(pub EXP_2_P1_1 = 2 P1_1);
io_expander_pin!(pub EXP_2_P1_2 = 2 P1_2);
io_expander_pin!(pub EXP_2_P1_3 = 2 P1_3);
io_expander_pin!(pub EXP_2_P1_4 = 2 P1_4);
io_expander_pin!(pub EXP_2_P1_5 = 2 P1_5);
io_expander_pin!(pub EXP_2_P1_6 = 2 P1_6);
io_expander_pin!(pub EXP_2_P1_7 = 2 P1_7);

pub const IO_EXPANDER_1_PINS: [io_expander::IoExpanderPinAddress<1>; 5] =
    [EXP_1_P1_3, EXP_1_P1_4, EXP_1_P1_5, EXP_1_P1_6, EXP_1_P1_7];

pub const IO_EXPANDER_2_PINS: [io_expander::IoExpanderPinAddress<2>; 16] = [
    EXP_2_P0_0, EXP_2_P0_1, EXP_2_P0_2, EXP_2_P0_3, EXP_2_P0_4, EXP_2_P0_5, EXP_2_P0_6, EXP_2_P0_7,
    EXP_2_P1_0, EXP_2_P1_1, EXP_2_P1_2, EXP_2_P1_3, EXP_2_P1_4, EXP_2_P1_5, EXP_2_P1_6, EXP_2_P1_7,
];

const DATA: PinSet<0> = const {
    let mut data = 0;

    let mut b = 0;

    while b < 8 {
        data |= 1 << DATA_PIN_INDEXES[b];

        b += 1;
    }

    if data != 0x0E8C0030 {
        panic!();
    }

    PinSet(data)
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

struct IoExpanderAddresses;

impl io_expander::IoExpanderI2cAddress<1> for IoExpanderAddresses {
    const I2C_ADDRESS: I2cAddress = IO_EXPANDER_1_ADDRESS;
}

impl io_expander::IoExpanderI2cAddress<2> for IoExpanderAddresses {
    const I2C_ADDRESS: I2cAddress = IO_EXPANDER_2_ADDRESS;
}

struct IoExpanderRegisters {
    io_expander_1_registers: io_expander::Registers<1, IoExpanderAddresses>,
    io_expander_2_registers: io_expander::Registers<2, IoExpanderAddresses>,
}

impl io_expander::IoExpanderSetResources for IoExpanderRegisters {
    fn all(&mut self) -> impl IntoIterator<Item = io_expander::DynResources<'_>> {
        [
            self.io_expander_1_registers.dyn_resources(),
            self.io_expander_2_registers.dyn_resources(),
        ]
    }
}

impl io_expander::IoExpanderSelector<1> for IoExpanderRegisters {
    fn select_io_expander(&mut self) -> io_expander::DynResources<'_> {
        self.io_expander_1_registers.dyn_resources()
    }
}

impl io_expander::IoExpanderSelector<2> for IoExpanderRegisters {
    fn select_io_expander(&mut self) -> io_expander::DynResources<'_> {
        self.io_expander_2_registers.dyn_resources()
    }
}

pub struct DriverResources<'a, M: RawMutex> {
    io_expander_set: Option<io_expander::SharedIoExpanderSet<'a, IoExpanderRegisters, M>>,
}

impl<'a, M: RawMutex> Default for DriverResources<'a, M> {
    fn default() -> Self {
        Self {
            io_expander_set: None,
        }
    }
}

struct PowerI2c<'a, 'b, M: RawMutex> {
    io_expander_set: &'a io_expander::SharedIoExpanderSet<'b, IoExpanderRegisters, M>,
}

impl<M: RawMutex> PowerI2c<'_, '_, M> {
    async fn write_async(&mut self, buffer: &[u8]) -> Result<(), I2cError> {
        self.io_expander_set
            .i2c()
            .write_async(POWER_SUPPLY_ADDRESS, buffer)
            .await
    }

    async fn write_read_async(
        &mut self,
        write_buffer: &[u8],
        read_buffer: &mut [u8],
    ) -> Result<(), I2cError> {
        self.io_expander_set
            .i2c()
            .write_read_async(POWER_SUPPLY_ADDRESS, write_buffer, read_buffer)
            .await
    }
}

pub struct Driver<'a, 'b, M: RawMutex = embassy_sync::blocking_mutex::raw::NoopRawMutex> {
    gpio: esp_hal::peripherals::GPIO<'b>,
    pin_cl: OutputPin<'b>,
    pin_le: OutputPin<'b>,
    pin_ckv: OutputPin<'b>,
    pin_sph: OutputPin<'b>,
    pins_data: [OutputPin<'b>; 8],
    io_expander_set: &'a io_expander::SharedIoExpanderSet<'b, IoExpanderRegisters, M>,
    panel_is_on: bool,
}

impl<'a, 'b, M: RawMutex> Driver<'a, 'b, M> {
    #[allow(clippy::too_many_arguments, clippy::large_stack_frames)]
    pub async fn new(
        gpio: esp_hal::peripherals::GPIO<'b>,

        gpio_cl: esp_hal::peripherals::GPIO0<'b>,
        gpio_le: esp_hal::peripherals::GPIO2<'b>,
        gpio_ckv: esp_hal::peripherals::GPIO32<'b>,
        gpio_sph: esp_hal::peripherals::GPIO33<'b>,

        gpio_data0: esp_hal::peripherals::GPIO4<'b>,
        gpio_data1: esp_hal::peripherals::GPIO5<'b>,
        gpio_data2: esp_hal::peripherals::GPIO18<'b>,
        gpio_data3: esp_hal::peripherals::GPIO19<'b>,
        gpio_data4: esp_hal::peripherals::GPIO23<'b>,
        gpio_data5: esp_hal::peripherals::GPIO25<'b>,
        gpio_data6: esp_hal::peripherals::GPIO26<'b>,
        gpio_data7: esp_hal::peripherals::GPIO27<'b>,

        spi_miso: esp_hal::peripherals::GPIO12<'b>,
        spi_mosi: esp_hal::peripherals::GPIO13<'b>,
        spi_sck: esp_hal::peripherals::GPIO14<'b>,
        spi_cs: esp_hal::peripherals::GPIO15<'b>,

        i2c: esp_hal::peripherals::I2C0<'b>,
        i2c_sda: esp_hal::peripherals::GPIO21<'b>,
        i2c_scl: esp_hal::peripherals::GPIO22<'b>,

        resources: &'a mut DriverResources<'b, M>,
    ) -> Result<Self, Error> {
        let mut io_expander_set = io_expander::IoExpanderSet::new(
            I2c::new(i2c, Default::default())
                .unwrap()
                .with_sda(i2c_sda)
                .with_scl(i2c_scl)
                .into_async(),
            IoExpanderRegisters {
                io_expander_1_registers: io_expander::Registers::new(),
                io_expander_2_registers: io_expander::Registers::new(),
            },
        )
        .await?;

        io_expander_set.set_as_output(VCOM_CTRL).await?;
        io_expander_set.set_as_output(PWRUP).await?;
        io_expander_set.set_as_output(WAKEUP).await?;
        io_expander_set.set_as_output(CL_ENABLE).await?;
        io_expander_set.set(CL_ENABLE).await?;

        {
            io_expander_set.set(WAKEUP).await?;
            delay_millis(1).await;
            io_expander_set
                .i2c
                .write_async(
                    POWER_SUPPLY_ADDRESS,
                    &[
                        0x09,       // Command
                        0b00011011, // Power up seq.
                        0b00000000, // Power up delay (3mS per rail)
                        0b00011011, // Power down seq.
                        0b00000000, // Power down delay (6mS per rail)
                    ],
                )
                .await?;
            delay_millis(1).await;
            io_expander_set.clear(WAKEUP).await?;
        }

        // Set SPI pins to input to reduce power consumption in deep sleep
        OutputPin::new_disabled(spi_miso);
        OutputPin::new_disabled(spi_mosi);
        OutputPin::new_disabled(spi_sck);
        OutputPin::new_disabled(spi_cs);

        io_expander_set.set_as_input(V_BAT_ENABLE).await?;
        io_expander_set.set_as_input(SD_ENABLE).await?;

        let pin_cl = OutputPin::new(gpio_cl);

        let pin_le = OutputPin::new(gpio_le);
        let pin_ckv = OutputPin::new(gpio_ckv);
        let pin_sph = OutputPin::new(gpio_sph);
        io_expander_set.set_as_output(OE).await?;
        io_expander_set.set_as_output(GMODE).await?;
        io_expander_set.set_as_output(SPV).await?;

        let pins_data = [
            OutputPin::new(gpio_data0),
            OutputPin::new(gpio_data1),
            OutputPin::new(gpio_data2),
            OutputPin::new(gpio_data3),
            OutputPin::new(gpio_data4),
            OutputPin::new(gpio_data5),
            OutputPin::new(gpio_data6),
            OutputPin::new(gpio_data7),
        ];

        for pin in IO_EXPANDER_1_PINS {
            io_expander_set.set_as_output(pin).await?;
        }

        for pin in IO_EXPANDER_2_PINS {
            io_expander_set.set_as_output(pin).await?;
        }

        let io_expander_set = resources
            .io_expander_set
            .insert(io_expander::SharedIoExpanderSet::new(io_expander_set));

        Ok(Self {
            gpio,
            pin_cl,
            pin_le,
            pin_ckv,
            pin_sph,
            pins_data,
            io_expander_set,
            panel_is_on: false,
        })
    }
}

impl<'a, M: RawMutex> Driver<'_, 'a, M> {
    fn power_i2c(&mut self) -> PowerI2c<'_, 'a, M> {
        PowerI2c {
            io_expander_set: self.io_expander_set,
        }
    }
}

impl<M: RawMutex> Driver<'_, '_, M> {
    fn gpio_write(&mut self, PinSet(set_pins): PinSet<0>, PinSet(clear_pins): PinSet<0>) {
        self.gpio
            .register_block()
            .out_w1ts()
            .write(|w| unsafe { w.bits(set_pins) });

        self.gpio
            .register_block()
            .out_w1tc()
            .write(|w| unsafe { w.bits(clear_pins) });
    }

    fn data_pins_write(&mut self, data_pins: PinSet<0>) {
        self.gpio_write(data_pins | CL, DATA | CL);
    }

    async fn pins_as_outputs(&mut self) -> Result<(), I2cError> {
        self.pin_le.enable();
        self.pin_ckv.enable();
        self.pin_sph.enable();

        self.io_expander_set.set_as_output(OE).await?;
        self.io_expander_set.set_as_output(GMODE).await?;
        self.io_expander_set.set_as_output(SPV).await?;

        self.pin_cl.enable();

        for pin_data in &mut self.pins_data {
            pin_data.enable();
        }

        Ok(())
    }

    async fn pins_z_state(&mut self) -> Result<(), I2cError> {
        self.pin_le.disable();
        self.pin_ckv.disable();
        self.pin_sph.disable();

        self.io_expander_set.set_as_input(OE).await?;
        self.io_expander_set.set_as_input(GMODE).await?;
        self.io_expander_set.set_as_input(SPV).await?;

        self.pin_cl.disable();

        for pin_data in &mut self.pins_data {
            pin_data.disable();
        }

        Ok(())
    }

    async fn read_power_good(&mut self) -> Result<u8, I2cError> {
        let mut power_good = 0;

        self.power_i2c()
            .write_read_async(&[0x0F], core::slice::from_mut(&mut power_good))
            .await?;

        Ok(power_good)
    }

    async fn power_is_good(&mut self) -> Result<bool, I2cError> {
        Ok(self.read_power_good().await? == 0b11111010)
    }

    async fn eink_on(&mut self) -> Result<(), Error> {
        if self.panel_is_on {
            return Ok(());
        }

        self.io_expander_set.set(WAKEUP).await?;
        delay_millis(5).await;

        // Enable all rails
        self.power_i2c().write_async(&[0x01, 0b00100000]).await?;

        // Modify power up sequence.
        self.power_i2c().write_async(&[0x09, 0b11100100]).await?;

        // Modify power down sequence  (VEE and VNEG are swapped)
        self.power_i2c().write_async(&[0x0b, 0b00011011]).await?;

        self.pins_as_outputs().await?;
        self.pin_le.clear();
        self.pin_cl.clear();
        self.pin_sph.set();
        self.io_expander_set.set(GMODE).await?;
        self.io_expander_set.set(SPV).await?;
        self.pin_ckv.clear();
        self.io_expander_set.clear(OE).await?;
        self.io_expander_set.set(PWRUP).await?;

        self.panel_is_on = true;

        let start_time = Instant::now();

        loop {
            delay_millis(1).await;

            if self.power_is_good().await? {
                break;
            }

            if start_time.elapsed() > Duration::from_millis(250) {
                self.eink_off().await?;

                return Err(Error::PowerIsBad);
            }
        }

        self.io_expander_set.set(VCOM_CTRL).await?;
        self.io_expander_set.set(OE).await?;

        Ok(())
    }

    pub async fn eink_off(&mut self) -> Result<(), Error> {
        if !self.panel_is_on {
            return Ok(());
        }

        self.io_expander_set.clear(VCOM_CTRL).await?;
        self.io_expander_set.clear(OE).await?;
        self.io_expander_set.clear(GMODE).await?;
        self.gpio
            .register_block()
            .out_w1tc()
            .write(|w| unsafe { w.bits((DATA | LE | CL).0) });
        self.pin_ckv.clear();
        self.pin_sph.clear();
        self.io_expander_set.clear(SPV).await?;
        self.io_expander_set.clear(PWRUP).await?;

        let start_time = Instant::now();

        loop {
            delay_millis(1).await;

            if self.read_power_good().await? == 0 {
                break;
            }

            if start_time.elapsed() > Duration::from_millis(250) {
                return Err(Error::PowerIsBad);
            }
        }

        self.io_expander_set.clear(WAKEUP).await?; // Disable 3V3 Switch for ePaper.
        self.power_i2c().write_async(&[0x01, 0b00000000]).await?;

        self.pins_z_state().await?;
        self.panel_is_on = false;

        Ok(())
    }

    async fn vscan_start(&mut self) -> Result<(), I2cError> {
        self.pin_ckv.set();
        delay_micros(7).await;
        self.io_expander_set.clear(SPV).await?;
        delay_micros(10).await;
        self.pin_ckv.clear();
        delay_micros(0).await;
        self.pin_ckv.set();
        delay_micros(8).await;
        self.io_expander_set.set(SPV).await?;
        delay_micros(10).await;
        self.pin_ckv.clear();
        delay_micros(0).await;
        self.pin_ckv.set();
        delay_micros(18).await;
        self.pin_ckv.clear();
        delay_micros(0).await;
        self.pin_ckv.set();
        delay_micros(18).await;
        self.pin_ckv.clear();
        delay_micros(0).await;
        self.pin_ckv.set();

        Ok(())
    }

    fn hscan_start(&mut self, data_pins: PinSet<0>) {
        self.pin_sph.clear();

        self.data_pins_write(data_pins);

        self.pin_sph.set();
        self.pin_ckv.set();
    }

    fn hscan_end(&mut self) {
        self.pin_ckv.clear();
        self.pin_le.set();
        self.pin_le.clear();
    }

    async fn clean(&mut self, mode: CleanMode, repititions: usize) -> Result<(), Error> {
        self.eink_on().await?;

        let data = DataBits8(match mode {
            CleanMode::Clean0 => 0b10101010,
            CleanMode::Clean1 => 0b01010101,
            CleanMode::Clean2 => 0b00000000,
            CleanMode::Clean3 => 0b11111111,
        });

        for _ in 0..repititions {
            self.vscan_start().await?;

            for _ in 0..HEIGHT {
                self.hscan_start(pin_lut(data));
                self.gpio_write(pin_lut(data) | CL, CL);

                for _ in 0..((WIDTH / 8) - 1) {
                    self.gpio_write(CL, CL);
                    self.gpio_write(CL, CL);
                }

                self.gpio_write(CL, CL);
                self.hscan_end();
            }

            delay_micros(230).await;
        }

        Ok(())
    }

    async fn update_1b(
        &mut self,
        buffer: &[[BlackAndWhiteColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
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

            delay_micros(230).await;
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
        buffer_changes: &[[BlackAndWhiteChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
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

            delay_micros(230).await;
        }

        self.clean(CleanMode::Clean2, 2).await?;
        self.clean(CleanMode::Clean3, 1).await?;
        self.vscan_start().await?;

        if !leave_on {
            self.eink_off().await?;
        }

        Ok(())
    }

    async fn update_3b(
        &mut self,
        buffer: &[[GreyscaleColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
        leave_on: bool,
    ) -> Result<(), Error> {
        self.eink_on().await?;

        self.clean(CleanMode::Clean1, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean0, 10).await?;
        self.clean(CleanMode::Clean2, 1).await?;
        self.clean(CleanMode::Clean1, 10).await?;

        for glut_row in &GLUT {
            let glut_one = |GreyscaleColorBits(n)| glut_row[usize::from(n & 0b01111111)];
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

            delay_micros(230).await;
        }

        self.clean(CleanMode::Clean3, 1).await?;
        self.vscan_start().await?;

        if !leave_on {
            self.eink_off().await?;
        }

        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Out of Space")]
pub struct OutOfSpaceError;

const BLACK_AND_WHITE_BUFFER_ROW_SIZE: usize = WIDTH / 8;

pub struct BlackAndWhiteBuffer<'a> {
    buffer_current: &'a mut [[BlackAndWhiteColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[BlackAndWhiteColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[BlackAndWhiteChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> BlackAndWhiteBuffer<'a> {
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

pub struct BlackAndWhiteDisplay<'a, 'b, 'c> {
    driver: &'a mut Driver<'b, 'c>,
    buffer_current: &'a mut [[BlackAndWhiteColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_new: &'a mut [[BlackAndWhiteColorBits; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
    buffer_changes: &'a mut [[BlackAndWhiteChanges; BLACK_AND_WHITE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b, 'c> BlackAndWhiteDisplay<'a, 'b, 'c> {
    pub fn new(
        driver: &'a mut Driver<'b, 'c>,
        BlackAndWhiteBuffer {
            buffer_current,
            buffer_new,
            buffer_changes,
        }: &'a mut BlackAndWhiteBuffer<'_>,
    ) -> Self {
        Self {
            driver,
            buffer_current,
            buffer_new,
            buffer_changes,
        }
    }
}

impl BlackAndWhiteDisplay<'_, '_, '_> {
    pub fn set_pixel(&mut self, point: Point, color: Gray2) {
        fn try_set_pixel(
            this: &mut BlackAndWhiteDisplay<'_, '_, '_>,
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

    pub async fn update(&mut self, leave_on: bool) -> Result<(), Error> {
        self.buffer_current.copy_from_slice(self.buffer_new);

        self.driver.update_1b(self.buffer_current, leave_on).await
    }

    pub async fn partial_update(&mut self, leave_on: bool) -> Result<(), Error> {
        for ((&current, &new), changes) in self
            .buffer_current
            .iter()
            .flatten()
            .zip(self.buffer_new.iter().flatten())
            .zip(self.buffer_changes.iter_mut().flatten())
        {
            let diffw = BlackAndWhiteColorBits(!new.0 & current.0);
            let diffb = BlackAndWhiteColorBits(new.0 & !current.0);

            *changes = white_lut(diffw) & black_lut(diffb);
        }

        self.driver
            .partial_update(self.buffer_changes, leave_on)
            .await?;

        self.buffer_current.copy_from_slice(self.buffer_new);

        Ok(())
    }
}

impl embedded_graphics::geometry::OriginDimensions for BlackAndWhiteDisplay<'_, '_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for BlackAndWhiteDisplay<'_, '_, '_> {
    type Color = Gray2;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        for row in self.buffer_new.as_mut_slice() {
            row.fill(BlackAndWhiteColorBits(if color.luma() > 0 {
                0
            } else {
                255
            }));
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

pub struct GrayscaleBuffer<'a> {
    buffer: &'a mut [[GreyscaleColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a> GrayscaleBuffer<'a> {
    pub fn new(buffer: &'a mut [u8; GRAYSCALE_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
        buffer.fill(255);

        let buffer = zerocopy::transmute_mut!(buffer);

        Self { buffer }
    }

    pub fn from_prefix(buffer: &'a mut [u8]) -> Option<(Self, &'a mut [u8])> {
        let (buffer, rest) = buffer.split_first_chunk_mut()?;

        Some((Self::new(buffer), rest))
    }
}

pub struct GrayscaleDisplay<'a, 'b, 'c> {
    driver: &'a mut Driver<'b, 'c>,
    buffer: &'a mut [[GreyscaleColorBits; GRAYSCALE_BUFFER_ROW_SIZE]; HEIGHT],
}

impl<'a, 'b, 'c> GrayscaleDisplay<'a, 'b, 'c> {
    pub fn new(
        driver: &'a mut Driver<'b, 'c>,
        GrayscaleBuffer { buffer }: &'a mut GrayscaleBuffer<'_>,
    ) -> Self {
        Self { driver, buffer }
    }
}

impl GrayscaleDisplay<'_, '_, '_> {
    pub fn set_pixel(&mut self, point: Point, color: Gray8) {
        fn try_set_pixel(
            this: &mut GrayscaleDisplay<'_, '_, '_>,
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

    pub async fn update(&mut self, leave_on: bool) -> Result<(), Error> {
        self.driver.update_3b(self.buffer, leave_on).await
    }
}

impl embedded_graphics::geometry::OriginDimensions for GrayscaleDisplay<'_, '_, '_> {
    fn size(&self) -> embedded_graphics::prelude::Size {
        embedded_graphics::prelude::Size {
            width: WIDTH as u32,
            height: HEIGHT as u32,
        }
    }
}

impl embedded_graphics::draw_target::DrawTarget for GrayscaleDisplay<'_, '_, '_> {
    type Color = Gray8;
    type Error = core::convert::Infallible;

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let luma = color.luma();

        for row in self.buffer.as_mut_slice() {
            row.fill(GreyscaleColorBits(luma | (luma << 4)));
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
