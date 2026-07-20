#![no_std]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
// #![deny(clippy::large_stack_frames)]

use embassy_sync::blocking_mutex::raw::RawMutex;
use esp_hal::{
    gpio::Flex,
    i2c::master::{Error as I2cError, I2c, I2cAddress},
};

#[macro_use]
mod block_if_dropped;

pub mod display;
pub mod io_expander;

const POWER_SUPPLY_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x48);
const IO_EXPANDER_1_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x20);
const IO_EXPANDER_2_ADDRESS: I2cAddress = I2cAddress::SevenBit(0x21);

#[derive(Clone)]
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

#[derive(Clone, Copy)]
struct ConstPinSet<const REGISTER: u8>(u32);

impl<const REGISTER: u8> PinSet<REGISTER> {
    const fn into_const(self) -> ConstPinSet<REGISTER> {
        let Self(pins) = self;
        ConstPinSet(pins)
    }
}

impl<const REGISTER: u8> core::ops::BitOr for ConstPinSet<REGISTER> {
    type Output = PinSet<REGISTER>;

    fn bitor(self, ConstPinSet(rhs): Self) -> Self::Output {
        PinSet(self.0 | rhs)
    }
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

// Power Supply Pins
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

pub struct Resources<'a, M: RawMutex> {
    io_expander_set: Option<io_expander::SharedIoExpanderSet<'a, IoExpanderRegisters, M>>,
}

impl<'a, M: RawMutex> Default for Resources<'a, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Resources<'_, M> {
    pub const fn new() -> Self {
        Self {
            io_expander_set: None,
        }
    }
}

impl Resources<'_, embassy_sync::blocking_mutex::raw::NoopRawMutex> {
    pub const fn new_single_executor() -> Self {
        Self::new()
    }
}

impl Resources<'_, embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex> {
    pub const fn new_multi_executor() -> Self {
        Self::new()
    }
}

struct PowerSupply<'a, 'b, M: RawMutex> {
    io_expander_set: &'a io_expander::SharedIoExpanderSet<'b, IoExpanderRegisters, M>,
}

impl<M: RawMutex> PowerSupply<'_, '_, M> {
    async fn read(&mut self, register_address: u8) -> Result<u8, I2cError> {
        let mut value = 0;

        self.io_expander_set
            .i2c()
            .write_read_async(
                POWER_SUPPLY_ADDRESS,
                &[register_address],
                core::slice::from_mut(&mut value),
            )
            .await
            .map(|()| value)
    }

    async fn write(&mut self, register_address: u8, value: u8) -> Result<(), I2cError> {
        self.io_expander_set
            .i2c()
            .write_async(POWER_SUPPLY_ADDRESS, &[register_address, value])
            .await
    }
}

#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    #[error("Display Error: {0}")]
    Display(#[from] display::Error),
    #[error(transparent)]
    I2c(#[from] I2cError),
}

pub struct Components<'a, 'b, M: RawMutex> {
    pub display_driver: display::Driver<'a, 'b, M>,
}

#[allow(clippy::too_many_arguments, clippy::large_stack_frames)]
pub async fn init<'a, 'b, M: RawMutex>(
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

    resources: &'a mut crate::Resources<'b, M>,
) -> Result<Components<'a, 'b, M>, Error> {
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
        embassy_time::Timer::after_millis(1).await;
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
        embassy_time::Timer::after_millis(1).await;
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

    Ok(Components {
        display_driver: display::Driver::new(
            gpio,
            pin_cl,
            pin_le,
            pin_ckv,
            pin_sph,
            pins_data,
            io_expander_set,
        ),
    })
}

fn ignore_infallible<T>(result: Result<T, core::convert::Infallible>) -> T {
    let Ok(value) = result;

    value
}
