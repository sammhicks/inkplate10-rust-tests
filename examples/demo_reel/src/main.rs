#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![deny(clippy::large_stack_frames)]

use defmt::info;
use embassy_time::Instant;
use embedded_graphics::{
    Drawable,
    draw_target::DrawTarget,
    geometry::{Dimensions, OriginDimensions, Point},
    pixelcolor::{Gray2, Gray4, Gray8, GrayColor},
    primitives::{Circle, Primitive, PrimitiveStyle},
};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;

use {esp_backtrace as _, esp_println as _};

// This creates a default app-descriptor required by the esp-idf bootloader.
// For more information see: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/app_image_format.html#application-description>
esp_bootloader_esp_idf::esp_app_desc!();

defmt::timestamp!("{=u64:tus}", Instant::now().as_micros());

#[allow(
    clippy::large_stack_frames,
    reason = "it's not unusual to allocate larger buffers etc. in main"
)]
#[esp_rtos::main]
async fn main(_spawner: embassy_executor::Spawner) {
    let config = esp_hal::Config::default().with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    let timg0 = esp_hal::timer::timg::TimerGroup::new(peripherals.TIMG0);
    let sw_interrupt =
        esp_hal::interrupt::software::SoftwareInterruptControl::new(peripherals.SW_INTERRUPT);
    esp_rtos::start(timg0.timer0, sw_interrupt.software_interrupt0);

    let psram = {
        let (data, len) = esp_hal::psram::Psram::new(
            peripherals.PSRAM,
            esp_hal::psram::PsramConfig {
                cache_speed: esp_hal::psram::PsramCacheSpeed::PsramCacheF80mS80m,
                ..Default::default()
            },
        )
        .raw_parts();

        unsafe { core::slice::from_raw_parts_mut(data, len) }
    };

    let (mut grayscale_buffer, psram) =
        inkplate10::display::grayscale::DisplayBuffer::from_prefix(psram).unwrap();

    let (mut black_and_white_buffer, psram) =
        inkplate10::display::black_and_white::DisplayBuffer::from_prefix(psram).unwrap();

    _ = psram;

    let mut resources = inkplate10::Resources::new_single_executor();

    let inkplate10::Components { mut display_driver } = inkplate10::init(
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
        peripherals.GPIO12,
        peripherals.GPIO13,
        peripherals.GPIO14,
        peripherals.GPIO15,
        peripherals.I2C0,
        peripherals.GPIO21,
        peripherals.GPIO22,
        &mut resources,
    )
    .await
    .unwrap();

    {
        let mut display = inkplate10::display::grayscale::Display::new(
            &mut display_driver,
            &mut grayscale_buffer,
        );

        for y in 800..(display.size().height as i32) {
            for x in 0..=255 {
                display.set_pixel(Point { x: x.into(), y }, Gray8::new(x).into());
            }
        }

        for luma in Gray4::BLACK.luma()..=Gray4::WHITE.luma() {
            let width = 75;
            let height = display.size().height - 800;

            let x = i32::from(luma) * width as i32;
            let y = 800;

            embedded_graphics::primitives::Rectangle::new(
                Point { x, y },
                embedded_graphics::geometry::Size { width, height },
            )
            .into_styled(PrimitiveStyle::with_fill(Gray4::new(luma)))
            .draw(&mut display);
        }

        for shrink in 0..7 {
            for y in 0..8 {
                for x in 0..12 {
                    let Ok(()) = Circle::new(
                        Point {
                            x: 100 * x + 5 * shrink,
                            y: 100 * y + 5 * shrink,
                        },
                        100 - 10 * shrink as u32,
                    )
                    .into_styled(PrimitiveStyle::with_fill(
                        if ((x + y) & 1) == 0 {
                            Gray8::new(32 * shrink as u8)
                        } else {
                            Gray8::new(32 * (6 - shrink) as u8)
                        }
                        .into(),
                    ))
                    .draw(&mut display);
                }
            }
        }

        let write_start = Instant::now();
        display.update(true).await.unwrap();
        info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);

        let temperature = display.driver().temperature().await.unwrap();
        defmt::info!("Temperature: {}", temperature);

        embassy_time::Timer::after_secs(3).await;

        display.set_orientation(inkplate10::display::Orientation::Portrait);

        let write_start = Instant::now();
        display
            .prepare_image_and_update(
                async |buffer| {
                    let mut ticker =
                        embassy_time::Ticker::every(embassy_time::Duration::from_millis(1));

                    let Ok(()) = buffer.clear(Gray4::WHITE);

                    ticker.next().await;

                    for y in 0..512 {
                        for x in 0..512 {
                            let color = Gray8::new(x.max(y) as u8).into();

                            buffer.set_pixel(Point { x, y }, color);

                            buffer.set_pixel(
                                buffer.bounding_box().bottom_right().unwrap_or_default()
                                    - Point { x, y },
                                color,
                            );
                        }

                        ticker.next().await;
                    }

                    let Ok(_) = embedded_graphics::text::Text::with_text_style(
                        "PORTRAIT",
                        buffer.bounding_box().bottom_right().unwrap_or_default() / 2,
                        embedded_graphics::mono_font::MonoTextStyle::new(
                            &embedded_graphics::mono_font::ascii::FONT_10X20,
                            Gray4::BLACK,
                        ),
                        embedded_graphics::text::TextStyleBuilder::new()
                            .alignment(embedded_graphics::text::Alignment::Center)
                            .baseline(embedded_graphics::text::Baseline::Middle)
                            .build(),
                    )
                    .draw(buffer);

                    defmt::info!("Ready");
                },
                true,
            )
            .await
            .unwrap();
        info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);

        let temperature = display.driver().temperature().await.unwrap();
        defmt::info!("Temperature: {}", temperature);

        embassy_time::Timer::after_secs(3).await;
    }

    {
        let mut display = inkplate10::display::black_and_white::Display::new(
            &mut display_driver,
            &mut black_and_white_buffer,
        );

        for shrink in 0..8 {
            for y in 0..8 {
                for x in 0..12 {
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
                display.update(true).await.unwrap();
                info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);
            } else {
                let write_start = Instant::now();
                display.partial_update(true).await.unwrap();
                info!(
                    "Partial: {}",
                    write_start.elapsed().as_millis() as f32 / 1000.
                );
            }
        }

        let temperature = display.driver().temperature().await.unwrap();
        defmt::info!("Temperature: {}", temperature);

        embassy_time::Timer::after_secs(3).await;

        let write_start = Instant::now();
        display
            .prepare_image_and_update(
                async |buffer| {
                    let top_left = buffer.bounding_box().top_left;
                    let bottom_right = buffer.bounding_box().top_left + buffer.size();

                    let mut ticker =
                        embassy_time::Ticker::every(embassy_time::Duration::from_millis(1));

                    for y in top_left.y..bottom_right.y {
                        for x in top_left.x..bottom_right.x {
                            buffer.set_pixel(
                                Point { x, y },
                                if ((x + y) / 8 % 2) == 0 {
                                    Gray2::BLACK
                                } else {
                                    Gray2::WHITE
                                },
                            );
                        }

                        ticker.next().await;
                    }

                    defmt::info!("Ready");
                },
                true,
            )
            .await
            .unwrap();
        info!("Draw: {}", write_start.elapsed().as_millis() as f32 / 1000.);
    }

    display_driver.eink_off().await.unwrap();
}
