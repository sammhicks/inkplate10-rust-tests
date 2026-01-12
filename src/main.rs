#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use core::fmt::Write;
use embedded_graphics::{
    Drawable,
    geometry::Point,
    mono_font::MonoTextStyle,
    pixelcolor::{Gray8, GrayColor},
    primitives::{Primitive, PrimitiveStyle, PrimitiveStyleBuilder, Rectangle},
};
use embedded_text::TextBox;
use embedded_text::style::TextBoxStyleBuilder;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::time::{Duration, Instant};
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

    let (buffer_3bit, _psram) = psram.split_first_chunk_mut().unwrap();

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
        buffer_3bit,
    )
    .unwrap();

    for luma in 0..=255 {
        let Ok(()) = embedded_graphics::primitives::Line::with_delta(
            Point {
                x: 10 + i32::from(luma),
                y: 200,
            },
            Point { x: 0, y: 100 },
        )
        .into_styled(PrimitiveStyle::with_stroke(Gray8::new(luma), 1))
        .draw(&mut display);
    }

    loop {
        for n in 0_u32.. {
            let character_style = MonoTextStyle::new(
                &embedded_graphics::mono_font::ascii::FONT_9X18,
                Gray8::BLACK,
            );

            let textbox_style = TextBoxStyleBuilder::new()
                .alignment(embedded_text::alignment::HorizontalAlignment::Center)
                .vertical_alignment(embedded_text::alignment::VerticalAlignment::Middle)
                .build();

            let bounds = Rectangle::new(
                Point { x: 10, y: 10 },
                embedded_graphics::prelude::Size {
                    width: 300,
                    height: 50,
                },
            );

            let Ok(()) = bounds
                .into_styled(
                    PrimitiveStyleBuilder::new()
                        .fill_color(Gray8::WHITE)
                        .stroke_color(Gray8::BLACK)
                        .stroke_width(3)
                        .stroke_alignment(embedded_graphics::primitives::StrokeAlignment::Inside)
                        .build(),
                )
                .draw(&mut display);

            let mut text = heapless::String::<64>::new();

            let _ = write!(&mut text, "Tick: {n}");

            let Ok(_) = TextBox::with_textbox_style(&text, bounds, character_style, textbox_style)
                .draw(&mut display);

            let write_start = Instant::now();
            display.display(true).unwrap();
            info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);

            delay.delay(Duration::from_secs(3));
        }
    }
}
