//! Replays the cases of `parity/ops.py` and reports the ones that differ.

use std::collections::BTreeMap;
use std::io::Read;

use imgops::{Border, Filter, Image};
use serde_json::Value;

use crate::Error;

pub struct Array {
    dtype: String,
    shape: Vec<usize>,
    bytes: Vec<u8>,
}

macro_rules! reader {
    ($name:ident, $t:ty, $tag:literal) => {
        pub fn $name(&self) -> Vec<$t> {
            assert_eq!(self.dtype, $tag);
            self.bytes.chunks_exact(size_of::<$t>()).map(|b| <$t>::from_le_bytes(b.try_into().unwrap())).collect()
        }
    };
}

impl Array {
    reader!(u8, u8, "|u1");
    reader!(i32, i32, "<i4");
    reader!(f32, f32, "<f4");
    reader!(f64, f64, "<f8");

    fn gray(&self) -> Image<u8> {
        Image::from_vec(self.shape[1], self.shape[0], self.u8())
    }
}

/// Largest difference; 0 only if all bits are the same. NaNs in the same place
/// are equal, but 0.0 and -0.0 are not.
fn diff<T: Copy + Into<f64>>(a: &[T], b: &[T]) -> f64 {
    if a.len() != b.len() {
        return f64::INFINITY;
    }
    let mut worst = 0.0f64;
    for (&a, &b) in a.iter().zip(b) {
        let (a, b): (f64, f64) = (a.into(), b.into());
        if a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()) {
            continue;
        }
        let d = (a - b).abs();
        worst = worst.max(if d.is_nan() { f64::INFINITY } else { d.max(f64::MIN_POSITIVE) });
    }
    worst
}

fn run(op: &str, args: &Value, a: &[Array]) -> f64 {
    let int = |k: &str, i: usize| args[k][i].as_u64().unwrap() as usize;
    let out = a.last().unwrap();
    match op {
        "resize_area" => diff(&imgops::resize_area(&a[0].gray(), int("size", 0), int("size", 1)).data, &out.u8()),
        "resize_linear" => diff(&imgops::resize_linear(&a[0].gray(), int("size", 0), int("size", 1)).data, &out.u8()),
        "widen" => {
            let image = Image::from_vec(a[0].shape[1], a[0].shape[0], a[0].f32());
            diff(&imgops::widen_linear_f32(&image, args["w"].as_u64().unwrap() as usize).data, &out.f32())
        }
        "rotation_matrix" => {
            let c = |i: usize| args["center"][i].as_f64().unwrap() as f32;
            diff(imgops::rotation_matrix(c(0), c(1), args["angle"].as_f64().unwrap()).as_flattened(), &out.f64())
        }
        "warp" => {
            let image = a[0].gray();
            let (cx, cy) = (image.w as f32 / 2.0, image.h as f32 / 2.0);
            let m = imgops::rotation_matrix(cx, cy, args["angle"].as_f64().unwrap());
            let border = if args["border"] == "zero" { Border::Zero } else { Border::Replicate };
            diff(&imgops::warp_affine(&image, &m, border).data, &out.u8())
        }
        "components" => {
            let image = a[0].gray();
            let mask = Image::from_vec(image.w, image.h, image.data.iter().map(|&v| v != 0).collect());
            let (labels, stats) = imgops::connected_components(&mask, args["eight"].as_bool().unwrap());
            let labels: Vec<i32> = labels.data.iter().map(|&v| v as i32).collect();
            let stats: Vec<i32> =
                stats.iter().flat_map(|c| [c.left, c.top, c.width, c.height, c.area].map(|v| v as i32)).collect();
            diff(&labels, &a[1].i32()).max(diff(&stats, &a[2].i32()))
        }
        "dilate" => diff(&imgops::dilate(&a[0].gray(), int("size", 0), int("size", 1)).data, &out.u8()),
        "open" => diff(&imgops::open(&a[0].gray(), int("size", 0), int("size", 1)).data, &out.u8()),
        "ink" => {
            let image = a[0].gray();
            let ink: Vec<u8> = imgops::ink(&image).iter().map(|&v| u8::from(v) * 255).collect();
            let blank = imgops::is_blank(&image) == args["blank"].as_bool().unwrap();
            if blank { diff(&ink, &out.u8()) } else { f64::INFINITY }
        }
        "jpeg" => {
            let pixels = a[0].u8().as_chunks::<3>().0.to_vec();
            diff(&imgops::encode_jpeg(&Image::from_vec(a[0].shape[1], a[0].shape[0], pixels)), &out.u8())
        }
        "webp" => {
            let pixels = a[0].u8().as_chunks::<3>().0.to_vec();
            let file = imgops::encode_webp(&Image::from_vec(a[0].shape[1], a[0].shape[0], pixels));
            diff(&file.unwrap_or_default(), &out.u8())
        }
        "bmp" | "tiff" => {
            let pixels = a[0].u8().as_chunks::<3>().0.to_vec();
            let image = Image::from_vec(a[0].shape[1], a[0].shape[0], pixels);
            let encode = if op == "bmp" { imgops::encode_bmp } else { imgops::encode_tiff };
            diff(&encode(&image), &out.u8())
        }
        "encode" => {
            let text = String::from_utf8(a[0].u8()).unwrap();
            let name = args["name"].as_str().unwrap();
            diff(&marker::output::encode_text(&text, name).unwrap_or_default(), &out.u8())
        }
        "lanczos" => {
            let pixels = a[0].u8().as_chunks::<3>().0.to_vec();
            let image = Image::from_vec(a[0].shape[1], a[0].shape[0], pixels);
            diff(imgops::resize_lanczos(&image, out.shape[1], out.shape[0]).data.as_flattened(), &out.u8())
        }
        "bilinear" | "bicubic" => {
            let filter = if op == "bilinear" { Filter::Bilinear } else { Filter::Bicubic };
            let image = a[0].gray();
            let image = Image::from_vec(image.w, image.h, image.data.iter().map(|&v| [v]).collect());
            diff(imgops::resize_pillow(&image, out.shape[1], out.shape[0], filter).data.as_flattened(), &out.u8())
        }
        "reduce" => diff(&imgops::reduce(&a[0].gray(), int("factors", 0), int("factors", 1)).data, &out.u8()),
        "thumbnail" => {
            let got = imgops::thumbnail(&a[0].gray(), args["side"].as_u64().unwrap() as usize);
            if [got.h, got.w] != out.shape[..] { f64::INFINITY } else { diff(&got.data, &out.u8()) }
        }
        "otsu" => diff(&[imgops::otsu_level(&a[0].gray()) as f64], &out.f64()),
        "shrink_area" => {
            let got = imgops::shrink_area(&a[0].gray(), args["f"].as_f64().unwrap());
            if [got.h, got.w] != out.shape[..] { f64::INFINITY } else { diff(&got.data, &out.u8()) }
        }
        "rgb_to_l" => diff(&imgops::rgb_to_l(&a[0].u8()), &out.u8()),
        "rgb_to_gray" => diff(&imgops::rgb_to_gray(&a[0].u8()), &out.u8()),
        "exp_f32" => diff(&a[0].f32().iter().map(|&x| pyext::exp_f32(x)).collect::<Vec<_>>(), &out.f32()),
        "log_f32" => diff(&a[0].f32().iter().map(|&x| pyext::log_f32(x)).collect::<Vec<_>>(), &out.f32()),
        "sum_f32" => {
            let x = a[0].f32();
            let got = [pyext::pairwise_sum_f32(&x), pyext::mean_f32(&x), pyext::median_f32(&x), pyext::std_f32(&x)];
            diff(&got, &out.f32())
        }
        "sum_f64" => {
            let x = a[0].f64();
            let q = args["q"].as_f64().unwrap();
            let got = [
                pyext::pairwise_sum(&x),
                pyext::mean(&x),
                pyext::median(&x),
                pyext::std_dev(&x),
                pyext::percentile(&x, q),
            ];
            diff(&got, &out.f64())
        }
        "logaddexp_f32" => {
            diff(&a[0].f32().iter().map(|&x| pyext::logaddexp_f32(0.0, -x)).collect::<Vec<_>>(), &out.f32())
        }
        _ => panic!("unknown op {op}"),
    }
}

/// Reads cases from standard input.
pub fn replay() -> Result<(), Error> {
    let mut input = std::io::stdin().lock();
    let mut take = |n: usize| -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes).map(|()| bytes)
    };
    let mut report: BTreeMap<String, (usize, usize, f64)> = BTreeMap::new();
    while let Ok(n) = take(4) {
        let n = u32::from_le_bytes(n.try_into().unwrap()) as usize;
        let head: Value = serde_json::from_slice(&take(n)?)?;
        let mut arrays = Vec::new();
        for spec in head["arrays"].as_array().unwrap() {
            let dtype = spec[0].as_str().unwrap().to_owned();
            let shape: Vec<usize> = spec[1].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
            let size = shape.iter().product::<usize>() * dtype[2..].parse::<usize>()?;
            arrays.push(Array { dtype, shape, bytes: take(size)? });
        }
        let op = head["op"].as_str().unwrap();
        let d = run(op, &head["args"], &arrays);
        let entry = report.entry(op.to_owned()).or_default();
        entry.0 += 1;
        if d > 0.0 {
            if entry.1 < 3 {
                println!(
                    "  {op} {} {:?}: off by {d}",
                    head["args"],
                    arrays.iter().map(|a| &a.shape).collect::<Vec<_>>()
                );
            }
            entry.1 += 1;
            entry.2 = entry.2.max(d);
        }
    }
    let (mut failed, mut total) = (report.is_empty(), 0);
    for (op, (cases, bad, worst)) in report {
        total += cases;
        println!("{op}: {}/{cases} equal, worst {worst}", cases - bad);
        failed |= bad > 0;
    }
    println!("{} {total}", if failed { "FAIL" } else { "PASS" });
    if failed { Err("operations differ".into()) } else { Ok(()) }
}
