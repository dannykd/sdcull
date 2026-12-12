//! SDCull: open an SD card, swipe/click Keep or Delete on each shot, export keepers to R2/S3.

mod export;
mod model;
mod scan;
mod ui;

fn main() {
    ui::run();
}
