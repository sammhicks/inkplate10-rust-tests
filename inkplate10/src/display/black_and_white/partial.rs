// use embassy_sync::blocking_mutex::raw::RawMutex;
// use embedded_graphics::{
//     geometry::Point,
//     pixelcolor::{Gray2, GrayColor},
// };

// use super::{COLOR_BUFFER_ROW_SIZE, ColorChanges, HEIGHT, Orientation, OutOfSpaceError};

// pub struct DisplayBuffer<'a> {
//     orientation: Orientation,
//     changes: &'a mut [[ColorChanges; COLOR_BUFFER_ROW_SIZE]; HEIGHT],
// }

// impl<'a> DisplayBuffer<'a> {
//     pub fn new(changes: &'a mut [u8; 2 * COLOR_BUFFER_ROW_SIZE * HEIGHT]) -> Self {
//         changes.fill(0);

//         let changes = zerocopy::transmute_mut!(changes);

//         Self {
//             orientation: Orientation::Landscape,
//             changes,
//         }
//     }

//     pub fn from_prefix(buffer: &'a mut [u8]) -> Result<(Self, &'a mut [u8]), OutOfSpaceError> {
//         // let (current, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
//         // let (new, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;
//         // let (changes, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

//         // Ok((Self::new(current, new, changes), buffer))

//         let (new, buffer) = buffer.split_first_chunk_mut().ok_or(OutOfSpaceError)?;

//         Ok((Self::new(new), buffer))
//     }

//     pub fn set_orientation(&mut self, orientation: Orientation) {
//         self.orientation = orientation;
//     }

//     pub fn set_pixel(&mut self, point: Point, color: Gray2) {
//         fn try_set_pixel(
//             this: &mut DisplayBuffer<'_>,
//             Point { x, y }: Point,
//             color_change: Option<Gray2>,
//         ) -> Option<()> {
//             let x = usize::try_from(x).ok()?;
//             let y = usize::try_from(y).ok()?;

//             let x_index = x / 8;
//             let x_subindex = (x % 8 / 4) > 0;
//             let x_bitindex = x % 4;

//             let cell = {
//                 let [major, minor] = &mut this.changes.get_mut(y)?.get_mut(x_index)?.0;

//                 if x_subindex { minor } else { major }
//             };

//             if color == Gray2::BLACK {
//                 cell.set_bit(x_bitindex);
//             } else {
//                 cell.clear_bit(x_bitindex);
//             }

//             Some(())
//         }

//         let _ = try_set_pixel(self, self.orientation.transform_point(point), color);
//     }
// }
