use esp_hal::i2c::master::{Error as I2cError, I2c, I2cAddress};

pub(crate) type ExpanderID = u8;

#[derive(Clone, Copy)]
struct PinIndex(u8);

impl PinIndex {
    fn mask(self) -> u8 {
        1 << self.0
    }
}

enum Port {
    Zero = 0,
    One = 1,
}

pub struct IoExpanderPinAddress<const IO_EXPANDER_ID: ExpanderID> {
    port: Port,
    pin_index: PinIndex,
}

pub(crate) struct PinAddress(Port, PinIndex);

impl PinAddress {
    pub(crate) const fn in_io_expander<const IO_EXPANDER_ID: ExpanderID>(
        self,
    ) -> IoExpanderPinAddress<IO_EXPANDER_ID> {
        let Self(port, pin_index) = self;

        IoExpanderPinAddress { port, pin_index }
    }
}

pub(crate) const P0_0: PinAddress = PinAddress(Port::Zero, PinIndex(0));
pub(crate) const P0_1: PinAddress = PinAddress(Port::Zero, PinIndex(1));
pub(crate) const P0_2: PinAddress = PinAddress(Port::Zero, PinIndex(2));
pub(crate) const P0_3: PinAddress = PinAddress(Port::Zero, PinIndex(3));
pub(crate) const P0_4: PinAddress = PinAddress(Port::Zero, PinIndex(4));
pub(crate) const P0_5: PinAddress = PinAddress(Port::Zero, PinIndex(5));
pub(crate) const P0_6: PinAddress = PinAddress(Port::Zero, PinIndex(6));
pub(crate) const P0_7: PinAddress = PinAddress(Port::Zero, PinIndex(7));

pub(crate) const P1_0: PinAddress = PinAddress(Port::One, PinIndex(0));
pub(crate) const P1_1: PinAddress = PinAddress(Port::One, PinIndex(1));
pub(crate) const P1_2: PinAddress = PinAddress(Port::One, PinIndex(2));
pub(crate) const P1_3: PinAddress = PinAddress(Port::One, PinIndex(3));
pub(crate) const P1_4: PinAddress = PinAddress(Port::One, PinIndex(4));
pub(crate) const P1_5: PinAddress = PinAddress(Port::One, PinIndex(5));
pub(crate) const P1_6: PinAddress = PinAddress(Port::One, PinIndex(6));
pub(crate) const P1_7: PinAddress = PinAddress(Port::One, PinIndex(7));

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
    INPORT0           @  0 = 0x00;
    INPORT1           @  1 = 0x01;
    OUTPORT0          @  2 = 0x02;
    OUTPORT1          @  3 = 0x03;
    POLINVPORT0       @  4 = 0x04;
    POLINVPORT1       @  5 = 0x05;
    CFGPORT0          @  6 = 0x06;
    CFGPORT1          @  7 = 0x07;
    OUTDRVST_REG00    @  8 = 0x40;
    OUTDRVST_REG01    @  9 = 0x41;
    OUTDRVST_REG10    @ 10 = 0x42;
    OUTDRVST_REG11    @ 11 = 0x43;
    INLAT_REG0        @ 12 = 0x44;
    INLAT_REG1        @ 13 = 0x45;
    PUPDEN_REG0       @ 14 = 0x46;
    PUPDEN_REG1       @ 15 = 0x47;
    PUPDSEL_REG0      @ 16 = 0x48;
    PUPDSEL_REG1      @ 17 = 0x49;
    INTMSK_REG0       @ 18 = 0x4A;
    INTMSK_REG1       @ 19 = 0x4B;
    INTSTAT_REG0      @ 20 = 0x4C;
    INTSTAT_REG1      @ 21 = 0x4D;
    OUTPORT_CONF      @ 22 = 0x4F;
}

const REGISTER_COUNT: usize = 23;

impl Port {
    fn input_register(&self) -> Register {
        match self {
            Self::Zero => INPORT0,
            Self::One => INPORT1,
        }
    }

    fn output_register(&self) -> Register {
        match self {
            Self::Zero => OUTPORT0,
            Self::One => OUTPORT0,
        }
    }

    fn configuration_register(&self) -> Register {
        match self {
            Self::Zero => CFGPORT0,
            Self::One => CFGPORT1,
        }
    }
}

pub struct IoExpander<const ID: ExpanderID> {
    address: I2cAddress,
    registers: [u8; REGISTER_COUNT],
}

impl<const ID: ExpanderID> IoExpander<ID> {
    pub async fn new(
        i2c: &mut I2c<'_, esp_hal::Async>,
        address: I2cAddress,
    ) -> Result<Self, I2cError> {
        let mut registers = [0; REGISTER_COUNT];

        i2c.write_read_async(address, &[0x00], &mut registers)
            .await?;

        Ok(Self { address, registers })
    }

    async fn read_register(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        Register { index, command }: Register,
    ) -> Result<u8, I2cError> {
        let register = &mut self.registers[index];

        i2c.write_read_async(self.address, &[command], core::slice::from_mut(register))
            .await?;

        Ok(*register)
    }

    async fn update_register(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        Register { index, command }: Register,
        action: impl FnOnce(&mut u8),
    ) -> Result<(), I2cError> {
        let register = &mut self.registers[index];

        action(register);

        i2c.write_async(self.address, &[command, *register]).await
    }

    async fn set_register_bit(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        register: Register,
        pin_index: PinIndex,
    ) -> Result<(), I2cError> {
        self.update_register(i2c, register, |value| *value |= pin_index.mask())
            .await
    }

    async fn clear_register_bit(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        register: Register,
        pin_index: PinIndex,
    ) -> Result<(), I2cError> {
        self.update_register(i2c, register, |value| *value &= !pin_index.mask())
            .await
    }

    pub async fn set_as_input(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError> {
        self.set_register_bit(i2c, port.configuration_register(), pin_index)
            .await
    }

    pub async fn set_as_output(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError> {
        // Write a low value before setting to output
        self.clear_register_bit(i2c, port.output_register(), pin_index)
            .await?;
        self.clear_register_bit(i2c, port.configuration_register(), pin_index)
            .await?;

        Ok(())
    }

    pub async fn set(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError> {
        self.set_register_bit(i2c, port.output_register(), pin_index)
            .await
    }

    pub async fn clear(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError> {
        self.clear_register_bit(i2c, port.output_register(), pin_index)
            .await
    }

    pub async fn pin_is_high(
        &mut self,
        i2c: &mut I2c<'_, esp_hal::Async>,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<bool, I2cError> {
        Ok((self.read_register(i2c, port.input_register()).await? & pin_index.mask()) > 0)
    }
}

pub(crate) struct PinInteraction<'a, 'd, const IO_EXPANDER_ID: ExpanderID> {
    io_expander: &'a mut IoExpander<IO_EXPANDER_ID>,
    i2c: &'a mut I2c<'d, esp_hal::Async>,
    bank_pin_address: IoExpanderPinAddress<IO_EXPANDER_ID>,
}

macro_rules! pin_interaction_methods {
    ($($name:ident),* $(,)?) => {
        impl<const IO_EXPANDER_ID: ExpanderID> PinInteraction<'_, '_, IO_EXPANDER_ID> {
            $(
                pub async fn $name(self) -> Result<(), I2cError> {
                    self.io_expander.$name(self.i2c, self.bank_pin_address).await
                }
            )*
        }
    };
}

pin_interaction_methods!(set_as_input, set_as_output, set, clear);

impl<const IO_EXPANDER_ID: ExpanderID> IoExpanderPinAddress<IO_EXPANDER_ID> {
    pub(crate) fn interact<'a, 'd>(
        self,
        io_expander: &'a mut IoExpander<IO_EXPANDER_ID>,
        i2c: &'a mut I2c<'d, esp_hal::Async>,
    ) -> PinInteraction<'a, 'd, IO_EXPANDER_ID> {
        PinInteraction {
            io_expander,
            i2c,
            bank_pin_address: self,
        }
    }
}
