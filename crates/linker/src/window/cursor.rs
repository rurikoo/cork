use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};

use wayland_client::QueueHandle;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;

use super::state::WaylandState;

const CURSOR_W: i32 = 12;
const CURSOR_H: i32 = 16;
const CURSOR_BYTES: usize = (CURSOR_W * CURSOR_H * 4) as usize;

const ARROW_BITMAP: [&[u8; 12]; 16] = [
    b"#           ",
    b"##          ",
    b"#.#         ",
    b"#..#        ",
    b"#...#       ",
    b"#....#      ",
    b"#.....#     ",
    b"#......#    ",
    b"#.......#   ",
    b"#........#  ",
    b"#.....##### ",
    b"#..#..#     ",
    b"#.# #..#    ",
    b"##  #..#    ",
    b"     #..#   ",
    b"      ##    ",
];

fn render_arrow_argb8888() -> [u8; CURSOR_BYTES] {
    let mut buf = [0u8; CURSOR_BYTES];
    let mut offset = 0;
    for row in ARROW_BITMAP {
        for &px in row {
            let argb: u32 = match px {
                b'#' => 0xFF00_0000,
                b'.' => 0xFFFF_FFFF,
                _ => 0x0000_0000,
            };
            buf[offset..offset + 4].copy_from_slice(&argb.to_ne_bytes());
            offset += 4;
        }
    }
    buf
}

pub(crate) struct FallbackCursor {
    surface: WlSurface,
    pool: WlShmPool,
    buffer: WlBuffer,
}

impl FallbackCursor {
    pub(crate) fn new(
        compositor: &WlCompositor,
        shm: &WlShm,
        qh: &QueueHandle<WaylandState>,
    ) -> Option<Self> {
        let raw_fd = unsafe { libc::memfd_create(c"cork-cursor".as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return None;
        }
        let mut file = unsafe { File::from_raw_fd(raw_fd) };
        let pixels = render_arrow_argb8888();
        if file.write_all(&pixels).is_err() {
            return None;
        }

        let pool = shm.create_pool(file.as_fd(), CURSOR_BYTES as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            CURSOR_W,
            CURSOR_H,
            CURSOR_W * 4,
            wl_shm::Format::Argb8888,
            qh,
            (),
        );
        let surface = compositor.create_surface(qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, CURSOR_W, CURSOR_H);
        surface.commit();

        Some(Self {
            surface,
            pool,
            buffer,
        })
    }

    pub(crate) fn surface(&self) -> &WlSurface {
        &self.surface
    }

    pub(crate) fn destroy(self) {
        self.surface.destroy();
        self.buffer.destroy();
        self.pool.destroy();
    }
}
