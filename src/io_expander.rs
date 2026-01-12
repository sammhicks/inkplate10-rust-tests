use esp_hal::i2c::master::{Error as I2cError, I2c, I2cAddress};

trait BitMaths<Index> {
    fn set_bit(&mut self, index: Index);
    fn clear_bit(&mut self, index: Index);
}

impl BitMaths<u8> for u8 {
    fn set_bit(&mut self, index: u8) {
        *self |= 1 << index;
    }

    fn clear_bit(&mut self, index: u8) {
        *self &= !(1 << index);
    }
}

pub enum PinMode {
    Input,
    Output,
    InputPullUp,
    InputPullDown,
}

pub enum PinState {
    Low = 0,
    High = 1,
}

enum Port {
    Zero,
    One,
}

pub struct PinAddress(Port, u8);

pub(crate) const P0_0: PinAddress = PinAddress(Port::Zero, 0);
pub(crate) const P0_1: PinAddress = PinAddress(Port::Zero, 1);
pub(crate) const P0_2: PinAddress = PinAddress(Port::Zero, 2);
pub(crate) const P0_3: PinAddress = PinAddress(Port::Zero, 3);
pub(crate) const P0_4: PinAddress = PinAddress(Port::Zero, 4);
pub(crate) const P0_5: PinAddress = PinAddress(Port::Zero, 5);
pub(crate) const P0_6: PinAddress = PinAddress(Port::Zero, 6);
pub(crate) const P0_7: PinAddress = PinAddress(Port::Zero, 7);

pub(crate) const P1_0: PinAddress = PinAddress(Port::One, 0);
pub(crate) const P1_1: PinAddress = PinAddress(Port::One, 1);
pub(crate) const P1_2: PinAddress = PinAddress(Port::One, 2);
pub(crate) const P1_3: PinAddress = PinAddress(Port::One, 3);
pub(crate) const P1_4: PinAddress = PinAddress(Port::One, 4);
pub(crate) const P1_5: PinAddress = PinAddress(Port::One, 5);
pub(crate) const P1_6: PinAddress = PinAddress(Port::One, 6);
pub(crate) const P1_7: PinAddress = PinAddress(Port::One, 7);

pub(crate) const ALL_PINS: [PinAddress; 16] = [
    P0_0, P0_1, P0_2, P0_3, P0_4, P0_5, P0_6, P0_7, P1_0, P1_1, P1_2, P1_3, P1_4, P1_5, P1_6, P1_7,
];

struct Register {
    index: usize,
    command: u8,
}

macro_rules! declare_registers {
    ($($name:ident @ $index:literal = $command:literal;)*) => {
        $(
            #[allow(dead_code)]
            const $name: Register = Register {
                index: $index,
                command: $command,
            };
        )*
    };
}

// PCAL6416 Register Addresses
declare_registers! {
    PCAL6416A_INPORT0           @  0 = 0x00;
    PCAL6416A_INPORT1           @  1 = 0x01;
    PCAL6416A_OUTPORT0          @  2 = 0x02;
    PCAL6416A_OUTPORT1          @  3 = 0x03;
    PCAL6416A_POLINVPORT0       @  4 = 0x04;
    PCAL6416A_POLINVPORT1       @  5 = 0x05;
    PCAL6416A_CFGPORT0          @  6 = 0x06;
    PCAL6416A_CFGPORT1          @  7 = 0x07;
    PCAL6416A_OUTDRVST_REG00    @  8 = 0x40;
    PCAL6416A_OUTDRVST_REG01    @  9 = 0x41;
    PCAL6416A_OUTDRVST_REG10    @ 10 = 0x42;
    PCAL6416A_OUTDRVST_REG11    @ 11 = 0x43;
    PCAL6416A_INLAT_REG0        @ 12 = 0x44;
    PCAL6416A_INLAT_REG1        @ 13 = 0x45;
    PCAL6416A_PUPDEN_REG0       @ 14 = 0x46;
    PCAL6416A_PUPDEN_REG1       @ 15 = 0x47;
    PCAL6416A_PUPDSEL_REG0      @ 16 = 0x48;
    PCAL6416A_PUPDSEL_REG1      @ 17 = 0x49;
    PCAL6416A_INTMSK_REG0       @ 18 = 0x4A;
    PCAL6416A_INTMSK_REG1       @ 19 = 0x4B;
    PCAL6416A_INTSTAT_REG0      @ 20 = 0x4C;
    PCAL6416A_INTSTAT_REG1      @ 21 = 0x4D;
    PCAL6416A_OUTPORT_CONF      @ 22 = 0x4F;
}

const REGISTER_COUNT: usize = 23;

pub struct IoExpanderWithI2C<'a, 'd, BANK> {
    i2c: &'a mut I2c<'d, esp_hal::Blocking>,
    address: I2cAddress,
    registers: &'a mut [u8; REGISTER_COUNT],

    _bank: core::marker::PhantomData<BANK>,
}

impl<'a, 'd, BANK> IoExpanderWithI2C<'a, 'd, BANK> {
    fn read_registers(&mut self) -> Result<(), I2cError> {
        self.i2c.write_read(self.address, &[0x00], self.registers)
    }

    fn read_register(&mut self, register: Register) -> Result<u8, I2cError> {
        self.i2c.write_read(
            self.address,
            &[register.command],
            core::slice::from_mut(&mut self.registers[register.index]),
        )?;

        Ok(self.registers[register.index])
    }

    fn write_register(&mut self, register: Register) -> Result<(), I2cError> {
        self.i2c.write(
            self.address,
            &[register.command, self.registers[register.index]],
        )
    }

    pub fn set_pin_mode(
        &mut self,
        PinAddress(port, pin): PinAddress,
        mode: PinMode,
    ) -> Result<(), I2cError> {
        let output_register = match port {
            Port::Zero => PCAL6416A_OUTPORT0,
            Port::One => PCAL6416A_OUTPORT1,
        };

        let configuration_register = match port {
            Port::Zero => PCAL6416A_CFGPORT0,
            Port::One => PCAL6416A_CFGPORT1,
        };

        let pull_up_down_enable_register = match port {
            Port::Zero => PCAL6416A_PUPDEN_REG0,
            Port::One => PCAL6416A_PUPDEN_REG1,
        };

        let pull_up_down_select_register = match port {
            Port::Zero => PCAL6416A_PUPDSEL_REG0,
            Port::One => PCAL6416A_PUPDSEL_REG1,
        };

        match mode {
            PinMode::Input => {
                self.registers[configuration_register.index].set_bit(pin);
                self.write_register(configuration_register)?;
            }
            PinMode::Output => {
                // Write a low value before setting to output

                self.registers[configuration_register.index].clear_bit(pin);
                self.registers[output_register.index].clear_bit(pin);
                self.write_register(output_register)?;
                self.write_register(configuration_register)?;
            }
            PinMode::InputPullUp => {
                self.registers[configuration_register.index].set_bit(pin);
                self.registers[pull_up_down_enable_register.index].set_bit(pin);
                self.registers[pull_up_down_select_register.index].set_bit(pin);
                self.write_register(configuration_register)?;
                self.write_register(pull_up_down_enable_register)?;
                self.write_register(pull_up_down_select_register)?;
            }
            PinMode::InputPullDown => {
                self.registers[configuration_register.index].set_bit(pin);
                self.registers[pull_up_down_enable_register.index].set_bit(pin);
                self.registers[pull_up_down_select_register.index].clear_bit(pin);
                self.write_register(configuration_register)?;
                self.write_register(pull_up_down_enable_register)?;
                self.write_register(pull_up_down_select_register)?;
            }
        }

        Ok(())
    }

    pub(crate) fn write(
        &mut self,
        PinAddress(port, pin): PinAddress,
        state: PinState,
    ) -> Result<(), I2cError> {
        let output_register = match port {
            Port::Zero => PCAL6416A_OUTPORT0,
            Port::One => PCAL6416A_OUTPORT1,
        };

        match state {
            PinState::High => self.registers[output_register.index].set_bit(pin),
            PinState::Low => self.registers[output_register.index].clear_bit(pin),
        }

        self.write_register(output_register)
    }

    pub fn read(&mut self, PinAddress(port, pin): PinAddress) -> Result<PinState, I2cError> {
        let input_register = match port {
            Port::Zero => PCAL6416A_INPORT0,
            Port::One => PCAL6416A_INPORT1,
        };

        Ok(if (self.read_register(input_register)? >> pin) > 0 {
            PinState::High
        } else {
            PinState::Low
        })
    }
}

pub struct IoExpander<BANK> {
    address: I2cAddress,
    registers: [u8; REGISTER_COUNT],
    _bank: core::marker::PhantomData<BANK>,
}

impl<BANK> IoExpander<BANK> {
    pub fn new(
        i2c: &mut I2c<'_, esp_hal::Blocking>,
        address: I2cAddress,
    ) -> Result<Self, I2cError> {
        let mut registers = [0; REGISTER_COUNT];

        IoExpanderWithI2C::<BANK> {
            i2c,
            address,
            registers: &mut registers,
            _bank: core::marker::PhantomData,
        }
        .read_registers()?;

        Ok(Self {
            address,
            registers,
            _bank: core::marker::PhantomData,
        })
    }

    pub fn with_i2c<'a, 'd>(
        &'a mut self,
        i2c: &'a mut I2c<'d, esp_hal::Blocking>,
    ) -> IoExpanderWithI2C<'a, 'd, BANK> {
        IoExpanderWithI2C {
            i2c,
            address: self.address,
            registers: &mut self.registers,
            _bank: core::marker::PhantomData,
        }
    }
}
