use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_time::{Duration, Instant};
use esp_hal::i2c::master::Error as I2cError;

use crate::{IoExpanderRegisters, OutputPin, PinSet, io_expander::SharedIoExpanderSet};

use crate::{CL, GMODE, LE, OE, PWRUP, SPV, VCOM_CTRL, WAKEUP};

mod black_and_white;
mod grayscale;

pub use black_and_white::{BlackAndWhiteBuffer, BlackAndWhiteDisplay};
pub use grayscale::{GrayscaleBuffer, GrayscaleDisplay};

const WIDTH: usize = 1200;
const HEIGHT: usize = 825;

const DATA_PIN_INDEXES: [u32; 8] = [4, 5, 18, 19, 23, 25, 26, 27];

const DATA: PinSet<0> = const {
    let mut data = 0;

    let mut b = 0;

    while b < 8 {
        data |= 1 << DATA_PIN_INDEXES[b];

        b += 1;
    }

    PinSet(data)
};

/// A bitset of the values D0 to D7 (NOT their pin addresses)
#[derive(Clone, Copy, zerocopy::Immutable, zerocopy::FromBytes, zerocopy::IntoBytes)]
struct DataBits(u8);

const fn pin_lut(DataBits(data_bits): DataBits) -> PinSet<0> {
    static PIN_LUT: [u32; 256] = const {
        let mut pin_lut = [0; 256];

        let mut i = 0_u32;

        while i < (pin_lut.len() as u32) {
            let mut b = 0;

            while b < 8 {
                pin_lut[i as usize] |= ((i >> b) & 1) << DATA_PIN_INDEXES[b];

                b += 1;
            }

            i += 1;
        }

        pin_lut
    };

    PinSet(PIN_LUT[data_bits as usize])
}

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

#[derive(Debug, defmt::Format)]
pub struct Celsius(pub i8);

#[derive(Debug, thiserror::Error)]
pub enum TemperatureError {
    #[error("Timeout while reading temperature")]
    Timeout,
    #[error(transparent)]
    I2c(#[from] I2cError),
}

pub struct Driver<'a, 'b, M: RawMutex> {
    gpio: esp_hal::peripherals::GPIO<'b>,
    pin_cl: OutputPin<'b>,
    pin_le: OutputPin<'b>,
    pin_ckv: OutputPin<'b>,
    pin_sph: OutputPin<'b>,
    pins_data: [OutputPin<'b>; 8],
    io_expander_set: &'a SharedIoExpanderSet<'b, IoExpanderRegisters, M>,
    panel_is_on: bool,
}

impl<'a, 'b, M: RawMutex> Driver<'a, 'b, M> {
    pub(crate) fn new(
        gpio: esp_hal::peripherals::GPIO<'b>,
        pin_cl: OutputPin<'b>,
        pin_le: OutputPin<'b>,
        pin_ckv: OutputPin<'b>,
        pin_sph: OutputPin<'b>,
        pins_data: [OutputPin<'b>; 8],
        io_expander_set: &'a SharedIoExpanderSet<'b, IoExpanderRegisters, M>,
    ) -> Self {
        Self {
            gpio,
            pin_cl,
            pin_le,
            pin_ckv,
            pin_sph,
            pins_data,
            io_expander_set,
            panel_is_on: false,
        }
    }
}

impl<'a, M: RawMutex> Driver<'_, 'a, M> {
    fn power_supply(&mut self) -> crate::PowerSupply<'_, 'a, M> {
        crate::PowerSupply {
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
        self.power_supply().read(0x0F).await
    }

    async fn power_is_good(&mut self) -> Result<bool, I2cError> {
        Ok(self.read_power_good().await? == 0b11111010)
    }

    pub async fn eink_on(&mut self) -> Result<(), Error> {
        block_if_dropped!({
            if self.panel_is_on {
                return Ok(());
            }

            self.io_expander_set.set(WAKEUP).await?;
            embassy_time::Timer::after_millis(5).await;

            // Enable all rails
            self.power_supply().write(0x01, 0b00100000).await?;

            // Modify power up sequence.
            self.power_supply().write(0x09, 0b11100100).await?;

            // Modify power down sequence  (VEE and VNEG are swapped)
            self.power_supply().write(0x0b, 0b00011011).await?;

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
                embassy_time::Timer::after_millis(1).await;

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
        })
    }

    pub async fn eink_off(&mut self) -> Result<(), Error> {
        block_if_dropped!({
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
                embassy_time::Timer::after_millis(1).await;

                if self.read_power_good().await? == 0 {
                    break;
                }

                if start_time.elapsed() > Duration::from_millis(250) {
                    return Err(Error::PowerIsBad);
                }
            }

            self.io_expander_set.clear(WAKEUP).await?; // Disable 3V3 Switch for ePaper.
            self.power_supply().write(0x01, 0b00000000).await?;

            self.pins_z_state().await?;
            self.panel_is_on = false;

            Ok(())
        })
    }

    async fn vscan_start(&mut self) -> Result<(), I2cError> {
        async fn delay_micros(micros: u64) {
            embassy_time::Timer::after_micros(micros).await;
        }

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

        let data = DataBits(match mode {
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

            embassy_time::Timer::after_micros(230).await;
        }

        Ok(())
    }

    pub async fn temperature(&mut self) -> Result<Celsius, TemperatureError> {
        block_if_dropped!({
            let panel_is_on = self.panel_is_on;

            if !panel_is_on {
                self.io_expander_set.set(WAKEUP).await?;
                self.io_expander_set.set(PWRUP).await?;
                embassy_time::Timer::after_millis(5).await;
            }

            self.power_supply().write(0x0D, 0b10000000).await?;

            let start_time = Instant::now();

            while (self.power_supply().read(0x0D).await? & 0b00100000) == 0 {
                if start_time.elapsed() > Duration::from_secs(1) {
                    return Err(TemperatureError::Timeout);
                }

                embassy_time::Timer::after_millis(1).await;
            }

            let temperature = self.power_supply().read(0x00).await?;

            if !panel_is_on {
                self.io_expander_set.clear(PWRUP).await?;
                self.io_expander_set.clear(WAKEUP).await?;
                embassy_time::Timer::after_millis(5).await;
            }

            Ok(Celsius(temperature.cast_signed()))
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Out of Space")]
pub struct OutOfSpaceError;
