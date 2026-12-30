//! The canvas, and the fit of each picture on it.

use super::*;
use crate::ffmpeg::export::{encoder_graph, InputAssignment};
use crate::ffmpeg::pictures::PictureFormat;
use crate::project::Resolution;

// -- computation: resolution ------------------------------------------------------------

#[test]
fn a_source_resolution_preset_carries_no_resolution_override() {
    let plan = plan_with(
        &[boundary(0, 1)],
        &sample_probe(),
        &sample_preset(),
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(video(&plan).canvas, None);
}

#[test]
fn a_custom_resolution_preset_carries_its_explicit_dimensions() {
    let mut preset = sample_preset();
    preset.resolution = ResolutionSetting::Custom(Resolution { w: 1280, h: 720 });
    let plan = plan_with(
        &[boundary(0, 1)],
        &sample_probe(),
        &preset,
        valid_path_facts(),
    )
    .unwrap();
    assert_eq!(video(&plan).canvas, Some(Resolution { w: 1280, h: 720 }));
}

// -- several sources (ADR 053) ----------------------------------------------------------

/// The canvas and the fit of each source of a plan of one piece of each of `probes`.
fn geometry_of(
    probes: &[MediaProbe],
    resolution: ResolutionSetting,
) -> (Option<Resolution>, Vec<Option<VideoFit>>) {
    let pieces: Vec<SegmentBoundary> = (0..probes.len())
        .map(|source| piece(source, 0, 90_000))
        .collect();
    let preset = Preset {
        resolution,
        ..sample_preset()
    };
    let plan = plan_sources(ExportStreams::VideoOnly, probes, &pieces, &preset).unwrap();
    let whole = |fit: &SourceFit| match fit {
        SourceFit::Whole(fit) => *fit,
        SourceFit::EachPicture(fit) => panic!("no picture changes here: {fit:?}"),
    };
    let fits = plan.sources.iter();
    let fits = fits.map(|source| source.fit.as_ref().map(whole)).collect();
    (video(&plan).canvas, fits)
}

fn fit(width: u32, height: u32, x: u32, y: u32) -> Option<VideoFit> {
    Some(VideoFit {
        width,
        height,
        x,
        y,
    })
}

#[test]
fn an_anamorphic_source_beside_a_full_hd_source_fits_the_full_hd_canvas() {
    // 720x480 at 32:27 shows 853x480 at 16:9 exactly, so it fills 1920x1080. Its SAR is not
    // 1, so it gets the fit step even though its aspect ratio is the canvas's.
    let anamorphic = video_probe(720, 480, Some((32, 27)), 0, Some((30_000, 1001)));
    let full_hd = video_probe(1920, 1080, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(&[anamorphic, full_hd], ResolutionSetting::Source),
        (
            Some(Resolution { w: 1920, h: 1080 }),
            vec![fit(1920, 1080, 0, 0), None]
        )
    );
}

#[test]
fn a_portrait_source_after_a_landscape_source_is_pillarboxed_on_the_landscape_canvas() {
    // The two display sizes have the same area, so the source of the earlier piece wins. The
    // portrait picture is 1080 high and 1080 x 9/16 = 607.5 wide, which rounds to 608, at
    // x = (1920 - 608) / 2 = 656. A coded portrait and a rotated landscape show the same.
    let landscape = video_probe(1920, 1080, None, 0, Some((30, 1)));
    for portrait in [
        video_probe(1080, 1920, None, 0, Some((30, 1))),
        video_probe(1920, 1080, None, 90, Some((30, 1))),
        video_probe(1920, 1080, None, 270, Some((30, 1))),
    ] {
        assert_eq!(
            geometry_of(&[landscape.clone(), portrait], ResolutionSetting::Source),
            (
                Some(Resolution { w: 1920, h: 1080 }),
                vec![None, fit(608, 1080, 656, 0)]
            )
        );
    }
}

#[test]
fn a_portrait_source_first_gives_a_portrait_canvas() {
    let portrait = video_probe(1080, 1920, None, 0, Some((30, 1)));
    let landscape = video_probe(1920, 1080, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(&[portrait, landscape], ResolutionSetting::Source),
        (
            Some(Resolution { w: 1080, h: 1920 }),
            vec![None, fit(1080, 608, 0, 656)]
        )
    );
}

#[test]
fn sources_of_one_size_sar_and_rotation_get_no_canvas_and_no_fit() {
    // As a single source always does: an anamorphic source keeps its own SAR, and no chain
    // scales (ADR 014 measurement 16).
    let anamorphic = || video_probe(720, 480, Some((32, 27)), 0, Some((30, 1)));
    assert_eq!(
        geometry_of(&[anamorphic(), anamorphic()], ResolutionSetting::Source),
        (None, vec![None, None])
    );
    assert_eq!(
        geometry_of(&[anamorphic()], ResolutionSetting::Source),
        (None, vec![None])
    );
    // An unknown SAR reads as square pixels, as the probe reads it.
    let square = video_probe(1920, 1080, Some((1, 1)), 0, Some((30, 1)));
    let unknown = video_probe(1920, 1080, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(&[square, unknown], ResolutionSetting::Source),
        (None, vec![None, None])
    );
    // Another rotation of the same coded size is another picture.
    let rotated = video_probe(1920, 1080, None, 90, Some((30, 1)));
    let upright = video_probe(1920, 1080, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(&[upright, rotated], ResolutionSetting::Source).0,
        Some(Resolution { w: 1920, h: 1080 })
    );
}

#[test]
fn a_preset_size_is_the_canvas_with_even_sides_and_fits_every_source() {
    // An odd side loses one pixel, and a side of 1 becomes 2. A source of the canvas's size
    // and square pixels needs no fit; one of another aspect ratio is pillarboxed.
    let full_hd = video_probe(1920, 1080, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(
            std::slice::from_ref(&full_hd),
            ResolutionSetting::Custom(Resolution { w: 1281, h: 721 })
        ),
        (
            Some(Resolution { w: 1280, h: 720 }),
            vec![fit(1280, 720, 0, 0)]
        )
    );
    assert_eq!(
        geometry_of(
            std::slice::from_ref(&full_hd),
            ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 })
        ),
        (Some(Resolution { w: 1920, h: 1080 }), vec![None])
    );
    let four_three = video_probe(640, 480, None, 0, Some((30, 1)));
    assert_eq!(
        geometry_of(
            &[four_three],
            ResolutionSetting::Custom(Resolution { w: 1920, h: 1080 })
        ),
        (
            Some(Resolution { w: 1920, h: 1080 }),
            vec![fit(1440, 1080, 240, 0)]
        )
    );
    assert_eq!(
        geometry_of(
            &[full_hd],
            ResolutionSetting::Custom(Resolution { w: 1, h: 3 })
        )
        .0,
        Some(Resolution { w: 2, h: 2 })
    );
}

#[test]
fn the_fit_rounds_to_an_even_side_a_tie_up_and_each_offset_down_to_an_even_number() {
    let canvas = Resolution { w: 1920, h: 1080 };
    let aspect = |num: i64, den: i64| Rational::new(num, den).unwrap();
    // 1080 x 607/1080 = 607, an odd number: the tie between 606 and 608 goes up.
    assert_eq!(
        fit_on_canvas(canvas, aspect(607, 1080)),
        fit(608, 1080, 656, 0)
    );
    // 1080 x 605.9/1080 rounds to 606, and the half of 1314 is 657, rounded down to 656.
    assert_eq!(
        fit_on_canvas(canvas, aspect(6059, 10_800)),
        fit(606, 1080, 656, 0)
    );
    // A wide picture takes the width, and its height rounds: 1920 / (21/9) = 822.86 -> 822,
    // at y = 129 rounded down to 128.
    assert_eq!(fit_on_canvas(canvas, aspect(21, 9)), fit(1920, 822, 0, 128));
    // The canvas's own aspect ratio fills it.
    assert_eq!(fit_on_canvas(canvas, aspect(16, 9)), fit(1920, 1080, 0, 0));
    // A side never rounds to nothing.
    assert_eq!(
        fit_on_canvas(canvas, aspect(1, 100_000)),
        fit(2, 1080, 958, 0)
    );
}

#[test]
fn the_display_size_rounds_the_width_half_up_and_swaps_for_a_quarter_turn() {
    // 720 x 32/27 = 853.33 -> 853; 704 x 10/11 = 640 exactly; 3 x 1/2 = 1.5 -> 2.
    let size_of = |width: u32, sar: (i64, i64), rotation: u16| {
        let geometry =
            display_geometry(&video_probe(width, 480, Some(sar), rotation, None)).unwrap();
        (geometry.width, geometry.height)
    };
    assert_eq!(size_of(720, (32, 27), 0), (853, 480));
    assert_eq!(size_of(704, (10, 11), 0), (640, 480));
    assert_eq!(size_of(3, (1, 2), 0), (2, 480));
    assert_eq!(size_of(720, (32, 27), 90), (480, 853));
    assert_eq!(size_of(720, (32, 27), 180), (853, 480));
}

/// The part of a source from `start` on, in ticks of 1/90000 s, whose pictures have `size` and
/// the sample aspect ratio `sar`.
fn pictures_from(start: i64, size: (u32, u32), sar: (i64, i64)) -> PictureRun {
    PictureRun {
        start: Pts::new(start),
        format: PictureFormat {
            width: size.0,
            height: size.1,
            sample_aspect_ratio: Rational::new(sar.0, sar.1).unwrap(),
        },
    }
}

/// The plan of `pieces` of sources with the probes and the pictures of `sources`.
fn plan_of_pictures(
    sources: &[(MediaProbe, Vec<PictureRun>)],
    pieces: &[SegmentBoundary],
    resolution: ResolutionSetting,
) -> ExportPlan {
    let frames = AudioFrames::default();
    let sources: Vec<PlanSource<'_>> = sources
        .iter()
        .zip(SOURCES)
        .map(|((probe, pictures), path)| PlanSource {
            path: Path::new(path),
            probe,
            audio_frames: &frames,
            other_audio_config: false,
            pictures,
        })
        .collect();
    let preset = Preset {
        resolution,
        ..sample_preset()
    };
    let request = PlanRequest {
        sources: &sources,
        destination: Some(Path::new(DESTINATION)),
        segments: pieces,
        preset: &preset,
        streams: ExportStreams::VideoOnly,
        audio_mode: ExportAudioMode::Encode,
        audio_gain_tenths_db: None,
    };
    build_plan(&request, inspect_from(several_path_facts())).unwrap()
}

#[test]
fn the_canvas_of_a_changing_source_has_the_largest_size_of_the_marked_parts() {
    // The size of the probe is the one of the first part. The largest part is from 20 s to 30 s.
    let second = 90_000;
    let one = (1, 1);
    let source = (
        video_probe(1280, 720, None, 0, Some((30, 1))),
        vec![
            pictures_from(second, (1280, 720), one),
            pictures_from(10 * second, (640, 360), one),
            pictures_from(20 * second, (1920, 1080), one),
            pictures_from(30 * second, (853, 481), one),
        ],
    );
    let sources = std::slice::from_ref(&source);
    for (pieces, wanted) in [
        // One part alone, also with points on its limits. The Out point is not in the piece.
        (&[(2, 4)][..], (1280, 720)),
        (&[(1, 10)], (1280, 720)),
        (&[(10, 20)], (640, 360)),
        (&[(12, 14), (15, 16)], (640, 360)),
        (&[(20, 30)], (1920, 1080)),
        // A side of the canvas is even.
        (&[(30, 40)], (852, 480)),
        // A piece in front of the first known picture.
        (&[(0, 1)], (1280, 720)),
        // Two parts, in one piece and in two, in any order.
        (&[(8, 12)], (1280, 720)),
        (&[(12, 14), (2, 4)], (1280, 720)),
        (&[(12, 14), (31, 32)], (852, 480)),
        // The largest part lies inside the piece.
        (&[(12, 32)], (1920, 1080)),
    ] {
        let pieces: Vec<_> = pieces
            .iter()
            .map(|&(from, to)| piece(0, from * second, to * second))
            .collect();
        let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Source);
        let (w, h) = wanted;
        assert_eq!(video(&plan).canvas, Some(Resolution { w, h }), "{pieces:?}");
        // Each picture of the source gets its fit, also when the pieces hold one size: the
        // decoder passes other sizes.
        assert!(matches!(
            plan.sources[0].fit,
            Some(SourceFit::EachPicture(_))
        ));
    }
    // The size of the preset is the canvas, and the pictures still get their fit.
    let custom = Resolution { w: 1000, h: 500 };
    let pieces = [piece(0, 2 * second, 4 * second)];
    let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Custom(custom));
    assert_eq!(video(&plan).canvas, Some(custom));
    assert!(matches!(
        plan.sources[0].fit,
        Some(SourceFit::EachPicture(_))
    ));
}

#[test]
fn the_canvas_of_two_sources_counts_the_sizes_of_a_changing_one() {
    let second = 90_000;
    let steady = (video_probe(1280, 720, None, 0, Some((30, 1))), Vec::new());
    let changing = (
        video_probe(1280, 720, None, 0, Some((30, 1))),
        vec![
            pictures_from(0, (1280, 720), (1, 1)),
            pictures_from(10 * second, (720, 1280), (1, 1)),
            // This shows 1920x1080.
            pictures_from(20 * second, (1440, 1080), (4, 3)),
        ],
    );
    let sources = [steady, changing];
    let plan = |from: i64, to: i64| {
        let pieces = [piece(0, 0, second), piece(1, from * second, to * second)];
        plan_of_pictures(&sources, &pieces, ResolutionSetting::Source)
    };
    // The size of the steady source is the canvas, so that source keeps its pictures. The first
    // one of two equal areas wins.
    for (from, to) in [(0, 5), (10, 15)] {
        let plan = plan(from, to);
        let canvas = Some(Resolution { w: 1280, h: 720 });
        assert_eq!(video(&plan).canvas, canvas);
        assert_eq!(plan.sources[0].fit, None);
        assert!(plan.sources[1].fit.is_some());
    }
    let plan = plan(15, 25);
    let canvas = Some(Resolution { w: 1920, h: 1080 });
    assert_eq!(video(&plan).canvas, canvas);
    let whole = fit(1920, 1080, 0, 0).map(SourceFit::Whole);
    assert_eq!(plan.sources[0].fit, whole);
    let wanted = PictureFit {
        sample_aspect_ratio: Rational::new(1, 1).unwrap(),
        others: vec![(1440, 1080, Rational::new(4, 3).unwrap())],
    };
    assert_eq!(plan.sources[1].fit, Some(SourceFit::EachPicture(wanted)));
}

#[test]
fn the_fit_names_each_size_with_another_aspect_ratio_once() {
    let (anamorphic, square) = ((4, 3), (1, 1));
    let runs = [
        pictures_from(0, (1440, 1080), anamorphic),
        pictures_from(1, (1920, 1080), square),
        pictures_from(2, (720, 540), anamorphic),
        pictures_from(3, (1920, 1080), square),
        pictures_from(4, (1280, 720), square),
        // One size with two aspect ratios keeps the first one.
        pictures_from(5, (1440, 1080), square),
        pictures_from(6, (1280, 720), anamorphic),
    ];
    let one = Rational::new(1, 1).unwrap();
    assert_eq!(
        picture_fit(&runs),
        Some(PictureFit {
            sample_aspect_ratio: Rational::new(4, 3).unwrap(),
            others: vec![(1920, 1080, one), (1280, 720, one)],
        })
    );
    assert_eq!(picture_fit(&[]), None);
}

#[test]
fn the_canvas_and_the_fit_take_one_aspect_ratio_for_a_size_from_the_marked_parts() {
    let second = 90_000;
    let (square, anamorphic) = ((1, 1), (4, 3));
    // One coded size shows 720x480 up to 10 s, and 960x480 behind that.
    let source = (
        video_probe(720, 480, None, 0, Some((30, 1))),
        vec![
            pictures_from(0, (720, 480), square),
            pictures_from(10 * second, (720, 480), anamorphic),
        ],
    );
    let sources = std::slice::from_ref(&source);
    for (pieces, width, sar) in [
        (&[(2, 4)][..], 720, square),
        // The part in front of the change is near the piece, but not in it.
        (&[(12, 14)], 960, anamorphic),
        // With both in the output, the first one counts for all pictures of this size.
        (&[(8, 12)], 720, square),
        (&[(12, 14), (2, 4)], 960, anamorphic),
    ] {
        let pieces: Vec<_> = pieces
            .iter()
            .map(|&(from, to)| piece(0, from * second, to * second))
            .collect();
        let plan = plan_of_pictures(sources, &pieces, ResolutionSetting::Source);
        let canvas = Some(Resolution { w: width, h: 480 });
        assert_eq!(video(&plan).canvas, canvas, "{pieces:?}");
        let wanted = PictureFit {
            sample_aspect_ratio: Rational::new(sar.0, sar.1).unwrap(),
            others: Vec::new(),
        };
        assert_eq!(plan.sources[0].fit, Some(SourceFit::EachPicture(wanted)));
    }
}

#[test]
fn the_plan_takes_each_size_of_the_marked_parts_once() {
    let runs: Vec<PictureRun> = (0..1_000)
        .map(|index| {
            let size = [(64, 48), (80, 48), (96, 48)][index as usize % 3];
            pictures_from(index * 10, size, (1, 1))
        })
        .collect();
    let held = |pieces: &[SegmentBoundary]| -> Vec<(i64, u32)> {
        held_runs(0, &runs, pieces)
            .iter()
            .map(|run| (run.start.value(), run.format.width))
            .collect()
    };
    let whole = piece(0, 0, 10_000);
    assert_eq!(held(&[whole; 100]), [(0, 64), (10, 80), (20, 96)]);
    assert_eq!(
        held(&[piece(0, 45, 55), whole]),
        [(40, 80), (50, 96), (0, 64)]
    );
    assert_eq!(held(&[piece(0, 42, 48), piece(1, 0, 100)]), [(40, 80)]);
}

/// The value of the FFmpeg expression `text` for a picture of `iw`x`ih`. It knows what the fit
/// step writes: numbers, `iw`, `ih`, the operators, brackets, and some functions.
fn value_of(text: &str, iw: f64, ih: f64) -> f64 {
    struct Reader<'a> {
        rest: &'a str,
        iw: f64,
        ih: f64,
    }
    impl Reader<'_> {
        fn takes(&mut self, sign: &str) -> bool {
            let rest = self.rest.strip_prefix(sign);
            self.rest = rest.unwrap_or(self.rest);
            rest.is_some()
        }
        fn sum(&mut self) -> f64 {
            let mut value = self.product();
            loop {
                if self.takes("+") {
                    value += self.product();
                } else if self.takes("-") {
                    value -= self.product();
                } else {
                    return value;
                }
            }
        }
        fn product(&mut self) -> f64 {
            let mut value = self.factor();
            loop {
                if self.takes("*") {
                    value *= self.factor();
                } else if self.takes("/") {
                    value /= self.factor();
                } else {
                    return value;
                }
            }
        }
        fn factor(&mut self) -> f64 {
            if self.takes("(") {
                let value = self.sum();
                assert!(self.takes(")"), "{}", self.rest);
                return value;
            }
            let is_word = |one: char| one.is_ascii_alphanumeric() || one == '.';
            let end = self.rest.find(|one| !is_word(one));
            let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
            self.rest = rest;
            match word {
                "iw" => return self.iw,
                "ih" => return self.ih,
                _ => {}
            }
            if !self.takes("(") {
                return word.parse().unwrap();
            }
            let mut values = vec![self.sum()];
            while self.takes(",") {
                values.push(self.sum());
            }
            assert!(self.takes(")"), "{}", self.rest);
            match (word, &values[..]) {
                ("if", [test, yes, no]) => {
                    if *test == 0.0 {
                        *no
                    } else {
                        *yes
                    }
                }
                ("gt", [a, b]) => f64::from(u8::from(a > b)),
                ("eq", [a, b]) => f64::from(u8::from(a == b)),
                ("max", [a, b]) => a.max(*b),
                ("floor", [a]) => a.floor(),
                _ => panic!("{word}{values:?}"),
            }
        }
    }
    let mut reader = Reader { rest: text, iw, ih };
    let value = reader.sum();
    assert_eq!(reader.rest, "", "{text}");
    value
}

#[test]
fn the_expressions_of_the_fit_give_the_numbers_of_the_plan_for_each_picture() {
    let one = (1, 1);
    let mut runs = vec![
        pictures_from(0, (1920, 1080), one),
        pictures_from(0, (1280, 720), one),
        pictures_from(0, (1080, 1920), one),
        pictures_from(0, (720, 576), (64, 45)),
        pictures_from(0, (720, 480), (8, 9)),
        pictures_from(0, (720, 482), (32, 27)),
        pictures_from(0, (1440, 1080), (4, 3)),
        pictures_from(0, (1, 4000), one),
        pictures_from(0, (4000, 1), one),
        pictures_from(0, (853, 481), one),
        pictures_from(0, (606, 1080), one),
        pictures_from(0, (607, 1080), one),
        pictures_from(0, (2, 2), one),
    ];
    // Many sizes near each other, for the ties of the rounding.
    for side in 0..40 {
        runs.push(pictures_from(0, (640 + side, 480), one));
        runs.push(pictures_from(0, (639, 460 + side), (16, 15)));
    }
    let probe = video_probe(1920, 1080, None, 0, Some((30, 1)));
    for (w, h) in [
        (1920, 1080),
        (1080, 1920),
        (1280, 720),
        (852, 480),
        (2, 2),
        (640, 480),
    ] {
        let canvas = Resolution { w, h };
        let source = (probe.clone(), runs.clone());
        let plan = plan_of_pictures(
            &[source],
            &[piece(0, 0, 90_000)],
            ResolutionSetting::Custom(canvas),
        );
        let inputs = InputAssignment::one_per_piece(&[0]);
        let graph = encoder_graph(&plan, &inputs);
        // scale=w='<width>':h='<height>':...,pad=<w>:<h>:'<x>':'<y>':eval=frame
        let step = graph.split_once("scale=w=").unwrap().1;
        let texts: Vec<&str> = step.split('\'').skip(1).step_by(2).take(4).collect();
        let [width, height, x, y] = texts[..] else {
            panic!("{graph}");
        };
        for run in &runs {
            let format = &run.format;
            let size = (format.width, format.height);
            let sar = format.sample_aspect_ratio;
            let aspect = super::super::geometry_of(size, sar, 0).unwrap().aspect;
            let wanted = fit_on_canvas(canvas, aspect).unwrap();
            let of_source = |text| value_of(text, size.0.into(), size.1.into());
            let scaled = (of_source(width), of_source(height));
            let place = |text| value_of(text, scaled.0, scaled.1);
            let found = [scaled.0, scaled.1, place(x), place(y)];
            let wanted = [wanted.width, wanted.height, wanted.x, wanted.y];
            assert_eq!(
                found,
                wanted.map(f64::from),
                "{size:?} {sar:?} on {canvas:?}"
            );
        }
    }
}
