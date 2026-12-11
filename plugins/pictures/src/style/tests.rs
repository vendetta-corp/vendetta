//! The grid style against the reference page's generator, and its PNG's limits.

use super::*;
use std::time::Instant;

const O: Cell = Cell::Off;
const N: Cell = Cell::On;
const H: Cell = Cell::Half;

/// What the reference page's `styleB` gives for its sample agents (`docs/dev/plans/avatars-styles.html`).
struct Expected {
    key: &'static str,
    project: &'static str,
    index: u32,
    from: [u8; 3],
    to: [u8; 3],
    angle: f64,
    on: [u8; 3],
    half: [u8; 3],
    cells: [[Cell; 5]; 5],
    /// `from`, `to`, and `on` with no project.
    alone: [[u8; 3]; 3],
}

#[rustfmt::skip]
const SAMPLES: &[Expected] = &[
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:6513270e-269e-4d37-b2a7-4de452e6b438",
        project: "vendetta",
        index: 1,
        from: [0x74, 0x80, 0xc8],
        to: [0x67, 0x40, 0x78],
        angle: 45.0,
        on: [0xf1, 0xf4, 0xff],
        half: [0xae, 0xd3, 0xf3],
        cells: [[O, N, N, N, O], [O, N, N, N, O], [O, H, O, H, O], [O, N, N, N, O], [O, O, O, O, O]],
        alone: [[0x31, 0x9b, 0x78], [0x00, 0x61, 0x6e], [0xea, 0xf9, 0xf2]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:d23f0824-128b-4f33-8c5c-7fd0a6a3a450",
        project: "vendetta",
        index: 6,
        from: [0x94, 0x75, 0xbc],
        to: [0x73, 0x3b, 0x69],
        angle: 225.0,
        on: [0xf7, 0xf2, 0xff],
        half: [0xc1, 0xcc, 0xf6],
        cells: [[O, N, N, N, O], [O, N, O, N, O], [H, N, O, N, H], [O, N, N, N, O], [O, O, O, O, O]],
        alone: [[0xb7, 0x69, 0x90], [0x81, 0x39, 0x3b], [0xff, 0xf0, 0xf7]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:9531985d-5d9d-49f8-9818-e811892f902b",
        project: "vendetta",
        index: 5,
        from: [0xb5, 0x76, 0x39],
        to: [0x60, 0x53, 0x00],
        angle: 135.0,
        on: [0xff, 0xf3, 0xe9],
        half: [0xf2, 0xc0, 0xb6],
        cells: [[O, O, N, O, O], [H, O, O, O, H], [O, N, O, N, O], [N, O, N, O, N], [O, H, N, H, O]],
        alone: [[0x81, 0x7b, 0xc5], [0x6d, 0x3d, 0x71], [0xf4, 0xf4, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:36f675cc-81e7-4ef5-a8e2-5d940ed90475",
        project: "vendetta",
        index: 0,
        from: [0xbf, 0x6c, 0x59],
        to: [0x76, 0x46, 0x00],
        angle: 315.0,
        on: [0xff, 0xf1, 0xed],
        half: [0xf1, 0xbe, 0xc9],
        cells: [[O, N, N, N, O], [O, N, H, N, O], [N, N, O, N, N], [N, O, O, O, N], [O, O, N, O, O]],
        alone: [[0x37, 0x90, 0xbf], [0x3e, 0x4e, 0x89], [0xea, 0xf7, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:6b0d549b-6f03-475a-9600-a35a099950d8",
        project: "vendetta",
        index: 2,
        from: [0x44, 0x9a, 0x6b],
        to: [0x00, 0x63, 0x60],
        angle: 45.0,
        on: [0xec, 0xf9, 0xf0],
        half: [0xc3, 0xd6, 0xac],
        cells: [[O, O, H, O, O], [O, H, O, H, O], [N, N, O, N, N], [N, N, O, N, N], [O, O, N, O, O]],
        alone: [[0x96, 0x74, 0xbb], [0x75, 0x3a, 0x65], [0xf8, 0xf2, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:8d116ece-1738-47d9-bd9c-172411e20b8f",
        project: "vendetta",
        index: 3,
        from: [0xb7, 0x69, 0x91],
        to: [0x81, 0x39, 0x37],
        angle: 315.0,
        on: [0xff, 0xf0, 0xf7],
        half: [0xdf, 0xc2, 0xe7],
        cells: [[O, O, O, O, O], [O, N, H, N, O], [N, O, H, O, N], [N, O, O, O, N], [O, H, N, H, O]],
        alone: [[0x33, 0x9b, 0x77], [0x00, 0x62, 0x69], [0xeb, 0xf9, 0xf2]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:90c192cf-d3ac-44af-8f21-ddb66cad4a26",
        project: "vendetta",
        index: 4,
        from: [0x2b, 0x92, 0xbc],
        to: [0x34, 0x51, 0x89],
        angle: 225.0,
        on: [0xea, 0xf8, 0xff],
        half: [0x9f, 0xda, 0xdd],
        cells: [[O, N, N, N, O], [O, H, O, H, O], [H, O, N, O, H], [N, N, O, N, N], [O, N, O, N, O]],
        alone: [[0x67, 0x84, 0xc9], [0x5a, 0x44, 0x82], [0xef, 0xf5, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:a170b338-3926-4059-b28c-105d1fb17c23",
        project: "shop",
        index: 2,
        from: [0xbd, 0x6e, 0x4f],
        to: [0x77, 0x45, 0x00],
        angle: 135.0,
        on: [0xff, 0xf2, 0xec],
        half: [0xf2, 0xbe, 0xc3],
        cells: [[O, H, O, H, O], [O, N, O, N, O], [N, H, N, H, N], [H, O, N, O, H], [O, O, H, O, O]],
        alone: [[0xc0, 0x6a, 0x63], [0x7d, 0x3f, 0x19], [0xff, 0xf1, 0xef]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:0fd630f1-f29d-4da9-953f-48f1a09f76b5",
        project: "shop",
        index: 1,
        from: [0x00, 0x97, 0xab],
        to: [0x00, 0x5b, 0x7f],
        angle: 135.0,
        on: [0xe8, 0xf9, 0xfc],
        half: [0xa3, 0xdb, 0xcf],
        cells: [[O, H, O, H, O], [N, O, N, O, N], [N, O, O, O, N], [O, H, N, H, O], [O, N, O, N, O]],
        alone: [[0x43, 0x8d, 0xc3], [0x35, 0x50, 0x89], [0xeb, 0xf7, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:0cb1e29c-658c-4a14-95e6-0af593bd04cf",
        project: "shop",
        index: 0,
        from: [0xaa, 0x6d, 0xa7],
        to: [0x7e, 0x38, 0x4f],
        angle: 135.0,
        on: [0xfc, 0xf1, 0xfb],
        half: [0xd3, 0xc6, 0xf0],
        cells: [[O, O, N, O, O], [N, O, O, O, N], [O, O, O, O, O], [N, O, N, O, N], [O, N, N, N, O]],
        alone: [[0x81, 0x7b, 0xc5], [0x69, 0x3f, 0x76], [0xf4, 0xf4, 0xff]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:8e81973e-0bec-47b0-b898-d190f9ebdacc",
        project: "company",
        index: 1,
        from: [0x00, 0x97, 0xad],
        to: [0x05, 0x58, 0x84],
        angle: 225.0,
        on: [0xe8, 0xf9, 0xfc],
        half: [0xa2, 0xdb, 0xd1],
        cells: [[O, H, H, H, O], [O, H, N, H, O], [N, O, O, O, N], [O, O, N, O, O], [O, N, O, N, O]],
        alone: [[0xbe, 0x68, 0x75], [0x80, 0x3c, 0x25], [0xff, 0xf0, 0xf2]],
    },
    Expected {
        key: "vendetta:conversation:v1/6:claude/36:6b4cb242-4a23-4596-a217-beaddbc496cb",
        project: "company",
        index: 0,
        from: [0xac, 0x6c, 0xa4],
        to: [0x7f, 0x38, 0x47],
        angle: 315.0,
        on: [0xfd, 0xf1, 0xfb],
        half: [0xd4, 0xc5, 0xef],
        cells: [[O, N, H, N, O], [N, N, N, N, N], [O, N, O, N, O], [O, N, O, N, O], [O, N, H, N, O]],
        alone: [[0xbc, 0x68, 0x80], [0x7f, 0x3c, 0x24], [0xff, 0xf0, 0xf4]],
    },
];

#[test]
fn matches_the_reference_page() {
    for s in SAMPLES {
        let grid = Grid::new(s.key, s.project, s.index);
        assert_eq!(
            grid,
            Grid {
                from: s.from,
                to: s.to,
                angle: s.angle,
                on: s.on,
                half: s.half,
                cells: s.cells
            },
            "{}",
            s.key
        );
        let alone = Grid::new(s.key, "", 0);
        assert_eq!(
            [alone.from, alone.to, alone.on],
            s.alone,
            "{} with no project",
            s.key
        );
        assert_eq!(alone.cells, s.cells, "the grid comes from the key alone");
    }
}

#[test]
fn same_key_same_bytes() {
    let s = &SAMPLES[0];
    assert_eq!(
        render(
            s.key,
            Slot {
                project: s.project,
                index: s.index
            }
        )
        .unwrap(),
        render(
            s.key,
            Slot {
                project: s.project,
                index: s.index
            }
        )
        .unwrap()
    );
}

#[test]
fn a_projects_pictures_differ_in_colour_and_grid() {
    let project = "vendetta";
    let grids: Vec<Grid> = (0..12)
        .map(|i| {
            Grid::new(
                &format!("vendetta:conversation:v1/6:claude/36:sample-{i}"),
                project,
                i,
            )
        })
        .collect();
    for (i, a) in grids.iter().enumerate() {
        for b in &grids[i + 1..] {
            assert_ne!(a.from, b.from);
            assert_ne!(a.cells, b.cells);
        }
    }
}

#[test]
fn every_grid_keeps_its_corners_empty_and_mirrors() {
    for i in 0..500 {
        let grid = Grid::new(&format!("key-{i}"), "", 0);
        for row in [0, 4] {
            assert_eq!([grid.cells[row][0], grid.cells[row][4]], [O, O]);
        }
        for line in grid.cells {
            assert_eq!(line, [line[4], line[3], line[2], line[1], line[0]]);
        }
        let used = grid.cells.iter().flatten().filter(|c| **c != O).count();
        assert!(used > 0, "key-{i} drew an empty grid");
    }
}

#[test]
fn draws_a_small_square_png_clear_outside_the_circle() {
    for s in SAMPLES {
        let bytes = render(
            s.key,
            Slot {
                project: s.project,
                index: s.index,
            },
        )
        .unwrap();
        assert!(bytes.len() <= 64 * 1024, "{} bytes", bytes.len());
        let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type),
            (SIDE, SIDE, png::ColorType::Rgba)
        );
        let at = |x: usize, y: usize| &pixels[(y * SIZE + x) * 4..][..4];
        assert_eq!(at(0, 0)[3], 0, "a corner is clear");
        assert_eq!(at(SIZE / 2, 2)[3], 255, "inside the edge is solid");
    }
}

#[test]
fn draws_quickly() {
    let s = &SAMPLES[0];
    render(
        s.key,
        Slot {
            project: s.project,
            index: s.index,
        },
    )
    .unwrap();
    let start = Instant::now();
    for _ in 0..10 {
        render(
            s.key,
            Slot {
                project: s.project,
                index: s.index,
            },
        )
        .unwrap();
    }
    let each = start.elapsed() / 10;
    // Release draws in about a millisecond; tests build with less optimisation.
    assert!(each.as_millis() < 50, "{each:?} each");
}
