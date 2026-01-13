#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use embedded_graphics::{
    Drawable,
    geometry::Point,
    pixelcolor::{Gray2, Gray8, GrayColor},
    primitives::{Circle, Primitive, PrimitiveStyle},
};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::time::Instant;
use log::info;

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_hal::main]
fn main() -> ! {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    let delay = Delay::new();

    delay.delay_millis(1000);

    esp_println::println!();
    esp_println::logger::init_logger_from_env();

    let psram = {
        let (data, len) = esp_hal::psram::psram_raw_parts(&peripherals.PSRAM);

        unsafe { core::slice::from_raw_parts_mut(data, len) }
    };

    let (buffer_3bit, psram) = psram.split_first_chunk_mut().unwrap();

    let (d_memory_new, psram) = psram.split_first_chunk_mut().unwrap();
    let (partial, psram) = psram.split_first_chunk_mut().unwrap();
    let (p_buffer, _psram) = psram.split_first_chunk_mut().unwrap();

    let mut display = inkplate10::Display::new(
        peripherals.GPIO,
        peripherals.GPIO0,
        peripherals.GPIO2,
        peripherals.GPIO32,
        peripherals.GPIO33,
        peripherals.GPIO4,
        peripherals.GPIO5,
        peripherals.GPIO18,
        peripherals.GPIO19,
        peripherals.GPIO23,
        peripherals.GPIO25,
        peripherals.GPIO26,
        peripherals.GPIO27,
        peripherals.I2C0,
        peripherals.GPIO21,
        peripherals.GPIO22,
        d_memory_new,
        partial,
        p_buffer,
        buffer_3bit,
    )
    .unwrap();

    {
        let mut display = display.drawable_3b();

        for shrink in 0..7 {
            for y in 0..8 {
                for x in 0..8 {
                    let Ok(()) = Circle::new(
                        Point {
                            x: 100 * x + 5 * shrink,
                            y: 100 * y + 5 * shrink,
                        },
                        100 - 10 * shrink as u32,
                    )
                    .into_styled(PrimitiveStyle::with_fill(if ((x + y) & 1) == 0 {
                        Gray8::new(32 * shrink as u8)
                    } else {
                        Gray8::new(32 * (6 - shrink) as u8)
                    }))
                    .draw(&mut display);
                }
            }
        }

        let write_start = Instant::now();
        display.display(true).unwrap();
        info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);

        delay.delay_millis(3000);
    }

    {
        let mut display = display.drawable_1b();

        for shrink in 0..8 {
            for y in 0..8 {
                for x in 0..8 {
                    let Ok(()) = Circle::new(
                        Point {
                            x: 100 * x + 5 * shrink,
                            y: 100 * y + 5 * shrink,
                        },
                        100 - 10 * shrink as u32,
                    )
                    .into_styled(PrimitiveStyle::with_fill(if ((shrink + x + y) & 1) > 0 {
                        Gray2::WHITE
                    } else {
                        Gray2::BLACK
                    }))
                    .draw(&mut display);
                }
            }

            if shrink == 0 {
                let write_start = Instant::now();
                display.display(true).unwrap();
                info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);
            } else {
                let write_start = Instant::now();
                display.partial_update(true).unwrap();
                info!(
                    "Partial: {}",
                    write_start.elapsed().as_millis() as f32 / 1000.
                );
            }
        }
    }

    display.eink_off().unwrap();

    loop {
        delay.delay_millis(1000);
    }
}
