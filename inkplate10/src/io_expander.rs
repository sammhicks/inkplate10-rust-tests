use embassy_sync::blocking_mutex::raw::RawMutex;
use esp_hal::i2c::master::{Error as I2cError, I2c, I2cAddress};

pub(crate) type IoExpanderID = u8;

#[derive(Clone, Copy)]
struct PinIndex(u8);

impl PinIndex {
    fn mask(self) -> u8 {
        1 << self.0
    }
}

#[derive(Clone, Copy)]
enum Port {
    Zero = 0,
    One = 1,
}

#[derive(Clone, Copy)]
pub struct IoExpanderPinAddress<const IO_EXPANDER_ID: IoExpanderID> {
    port: Port,
    pin_index: PinIndex,
}

pub(crate) struct PinAddress(Port, PinIndex);

impl PinAddress {
    pub(crate) const fn in_io_expander<const IO_EXPANDER_ID: IoExpanderID>(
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
            Self::One => OUTPORT1,
        }
    }

    fn configuration_register(&self) -> Register {
        match self {
            Self::Zero => CFGPORT0,
            Self::One => CFGPORT1,
        }
    }
}

pub trait IoExpanderI2cAddress<const ID: IoExpanderID> {
    const I2C_ADDRESS: I2cAddress;
}

pub struct DynResources<'a> {
    address: I2cAddress,
    registers: &'a mut [u8; REGISTER_COUNT],
}

pub struct Registers<const ID: IoExpanderID, A: IoExpanderI2cAddress<ID>> {
    registers: [u8; REGISTER_COUNT],
    _io_expander: core::marker::PhantomData<fn(&A)>,
}

impl<const ID: IoExpanderID, A: IoExpanderI2cAddress<ID>> Registers<ID, A> {
    pub const fn new() -> Self {
        Self {
            registers: [0; REGISTER_COUNT],
            _io_expander: core::marker::PhantomData,
        }
    }

    pub fn dyn_resources(&mut self) -> DynResources<'_> {
        DynResources {
            address: A::I2C_ADDRESS,
            registers: &mut self.registers,
        }
    }
}

impl<const ID: IoExpanderID, A: IoExpanderI2cAddress<ID>> Default for Registers<ID, A> {
    fn default() -> Self {
        Self::new()
    }
}

pub trait IoExpanderSetResources {
    fn all(&mut self) -> impl IntoIterator<Item = DynResources<'_>>;
}

pub trait IoExpanderSelector<const ID: IoExpanderID>: IoExpanderSetResources {
    fn select_io_expander(&mut self) -> DynResources<'_>;
}

pub struct Interaction<'a, 'b, const ID: IoExpanderID> {
    i2c: &'a mut I2c<'b, esp_hal::Async>,
    address: I2cAddress,
    registers: &'a mut [u8; REGISTER_COUNT],
}

impl<const ID: IoExpanderID> Interaction<'_, '_, ID> {
    async fn read_register(
        &mut self,
        Register { index, command }: Register,
    ) -> Result<u8, I2cError> {
        let register = &mut self.registers[index];

        self.i2c
            .write_read_async(self.address, &[command], core::slice::from_mut(register))
            .await?;

        Ok(*register)
    }

    async fn update_register(
        &mut self,
        Register { index, command }: Register,
        action: impl FnOnce(&mut u8),
    ) -> Result<(), I2cError> {
        let register = &mut self.registers[index];

        action(register);

        self.i2c
            .write_async(self.address, &[command, *register])
            .await
    }

    async fn set_register_bit(
        &mut self,
        register: Register,
        pin_index: PinIndex,
    ) -> Result<(), I2cError> {
        self.update_register(register, |value| *value |= pin_index.mask())
            .await
    }

    async fn clear_register_bit(
        &mut self,
        register: Register,
        pin_index: PinIndex,
    ) -> Result<(), I2cError> {
        self.update_register(register, |value| *value &= !pin_index.mask())
            .await
    }
}

pub struct IoExpanderSet<'a, S: IoExpanderSetResources> {
    pub(crate) i2c: I2c<'a, esp_hal::Async>,
    resources: S,
}

impl<'a, S: IoExpanderSetResources> IoExpanderSet<'a, S> {
    pub async fn new(mut i2c: I2c<'a, esp_hal::Async>, mut resources: S) -> Result<Self, I2cError> {
        for DynResources { address, registers } in resources.all() {
            i2c.write_read_async(address, &[0x00], registers).await?;
        }

        Ok(Self { i2c, resources })
    }

    pub fn select_io_expander<const ID: IoExpanderID>(&mut self) -> Interaction<'_, 'a, ID>
    where
        S: IoExpanderSelector<ID>,
    {
        let DynResources { address, registers } = self.resources.select_io_expander();

        Interaction {
            i2c: &mut self.i2c,
            address,
            registers,
        }
    }

    pub async fn set_as_input<const ID: IoExpanderID>(
        &mut self,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError>
    where
        S: IoExpanderSelector<ID>,
    {
        self.select_io_expander::<ID>()
            .set_register_bit(port.configuration_register(), pin_index)
            .await
    }

    pub async fn set_as_output<const ID: IoExpanderID>(
        &mut self,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError>
    where
        S: IoExpanderSelector<ID>,
    {
        let mut io_expander = self.select_io_expander::<ID>();

        // Write a low value before setting to output
        io_expander
            .clear_register_bit(port.output_register(), pin_index)
            .await?;
        io_expander
            .clear_register_bit(port.configuration_register(), pin_index)
            .await?;

        Ok(())
    }

    pub async fn set<const ID: IoExpanderID>(
        &mut self,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError>
    where
        S: IoExpanderSelector<ID>,
    {
        self.select_io_expander::<ID>()
            .set_register_bit(port.output_register(), pin_index)
            .await
    }

    pub async fn clear<const ID: IoExpanderID>(
        &mut self,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<(), I2cError>
    where
        S: IoExpanderSelector<ID>,
    {
        self.select_io_expander::<ID>()
            .clear_register_bit(port.output_register(), pin_index)
            .await
    }

    pub async fn pin_is_high<const ID: IoExpanderID>(
        &mut self,
        IoExpanderPinAddress { port, pin_index }: IoExpanderPinAddress<ID>,
    ) -> Result<bool, I2cError>
    where
        S: IoExpanderSelector<ID>,
    {
        Ok((self
            .select_io_expander::<ID>()
            .read_register(port.input_register())
            .await?
            & pin_index.mask())
            > 0)
    }
}

pub(crate) struct IoExpanderSetI2c<'a, 'b, S: IoExpanderSetResources, M: RawMutex> {
    io_expander_set: &'a embassy_sync::mutex::Mutex<M, IoExpanderSet<'b, S>>,
}

impl<S: IoExpanderSetResources, M: RawMutex> IoExpanderSetI2c<'_, '_, S, M> {
    pub(crate) async fn write_async(
        &mut self,
        address: I2cAddress,
        buffer: &[u8],
    ) -> Result<(), I2cError> {
        self.io_expander_set
            .lock()
            .await
            .i2c
            .write_async(address, buffer)
            .await
    }

    pub(crate) async fn write_read_async(
        &mut self,
        address: I2cAddress,
        write_buffer: &[u8],
        read_buffer: &mut [u8],
    ) -> Result<(), I2cError> {
        self.io_expander_set
            .lock()
            .await
            .i2c
            .write_read_async(address, write_buffer, read_buffer)
            .await
    }
}

pub struct SharedIoExpanderSet<'a, S: IoExpanderSetResources, M: RawMutex> {
    io_expander_set: embassy_sync::mutex::Mutex<M, IoExpanderSet<'a, S>>,
}

impl<'a, S: IoExpanderSetResources, M: RawMutex> SharedIoExpanderSet<'a, S, M> {
    pub fn new(io_expander_set: IoExpanderSet<'a, S>) -> Self {
        Self {
            io_expander_set: embassy_sync::mutex::Mutex::new(io_expander_set),
        }
    }

    pub(crate) fn i2c(&self) -> IoExpanderSetI2c<'_, 'a, S, M> {
        IoExpanderSetI2c {
            io_expander_set: &self.io_expander_set,
        }
    }
}

macro_rules! generate_deferred_methods {
    ($($name:ident),* $(,)?) => {
        impl<'a, S: IoExpanderSetResources, M: RawMutex> SharedIoExpanderSet<'a, S, M> {
            $(
                pub async fn $name<const ID: IoExpanderID>(
                    &self,
                    io_expander_pin_address: IoExpanderPinAddress<ID>,
                ) -> Result<(), I2cError>
                where
                    S: IoExpanderSelector<ID>,
                {
                    self.io_expander_set
                        .lock()
                        .await
                        .$name(io_expander_pin_address)
                        .await
                }
            )*
        }
    };
}

generate_deferred_methods!(set_as_input, set_as_output, set, clear);
