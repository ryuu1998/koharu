//! Moebius inpainting, fine-tuned on manga: a 0.2B latent diffusion model
//! that redraws what's under a mask.
//!
//! The network and its sampler are Moebius's; the weights, the crop around
//! the lettering, and the settings are Axis Studio's, which publishes the
//! fine-tune.
//! https://github.com/hustvl/Moebius/tree/aa1438078b4a04fb2028adf8651cae0cb93c330f
//! https://huggingface.co/manga-cleaner-dev/axis-models/blob/55072bb1bcdfd5a8e491f6bd725d21ac15a8946b/docs/moebius.md

mod graph;

use anyhow::{Result, ensure};
use image::{GrayImage, Luma, RgbImage, imageops};
use koharu_runtime::{Library, Repository, Turn};
use koharu_torch::{Device, Generator, Kind, Tensor};

use self::graph::Graph;

const REPOSITORY: Repository = Repository::model(
    "manga-cleaner-dev/axis-models",
    "55072bb1bcdfd5a8e491f6bd725d21ac15a8946b",
);

/// The side of the square it redraws, the one size its graphs take.
pub const SIDE: u32 = 512;
/// How far apart the squares over a larger image are.
const STRIDE: usize = 384;

/// `DDIMScheduler`'s training steps and `scaled_linear` betas.
const TRAINED: usize = 1000;
const BETAS: [f64; 2] = [0.00085, 0.012];
/// The sampling steps. The first is skipped, a strength of 0.99.
const STEPS: usize = 20;
/// Axis Studio's guidance for the fine-tune, against upstream's 4.5.
const GUIDANCE: f64 = 2.0;
const NOISE_OFFSET: f64 = 0.0357;

#[derive(Debug)]
pub struct Moebius {
    device: Device,
    kind: Kind,
    encoder: Graph,
    unet: Graph,
    decoder: Graph,
}

impl Moebius {
    pub async fn load(device: &crate::Device) -> Result<Self> {
        let (device, _) = crate::torch::device(device);
        // The precision the weights are stored and published to run in: BF16
        // would round the decoded pixels to steps of a level.
        let kind = match device {
            Device::Cuda(_) => Kind::Half,
            _ => Kind::Float,
        };
        let [
            encoder,
            encoder_weights,
            unet,
            unet_weights,
            decoder,
            decoder_weights,
        ] = REPOSITORY
            .resolve([
                "openvino/vae_encoder.xml",
                "openvino/vae_encoder.bin",
                "openvino/moebius_unet.xml",
                "openvino/moebius_unet.bin",
                "openvino/vae_decoder.xml",
                "openvino/vae_decoder.bin",
            ])
            .await?;
        let _turn = Turn::take(Library::Torch);
        Ok(Self {
            device,
            kind,
            encoder: Graph::load(&encoder, &encoder_weights, device, kind)?,
            unet: Graph::load(&unet, &unet_weights, device, kind)?,
            decoder: Graph::load(&decoder, &decoder_weights, device, kind)?,
        })
    }

    /// `image` as the model draws it where `mask` is set. An image larger
    /// than [`SIDE`] goes a square at a time, each seeing what the ones
    /// before it drew.
    pub fn inference(&self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
        ensure!(
            image.dimensions() == mask.dimensions(),
            "image and mask dimensions differ: image={:?}, mask={:?}",
            image.dimensions(),
            mask.dimensions()
        );
        let (width, height) = image.dimensions();
        ensure!(width > 0 && height > 0, "image dimensions must be non-zero");
        let mut drawn = image.clone();
        let mut left = mask.clone();
        for y in starts(height) {
            for x in starts(width) {
                let (across, down) = (SIDE.min(width - x), SIDE.min(height - y));
                let hole = imageops::crop_imm(&left, x, y, across, down).to_image();
                if hole.pixels().all(|pixel| pixel.0[0] == 0) {
                    continue;
                }
                let crop = imageops::crop_imm(&drawn, x, y, across, down).to_image();
                // Past the image's edge the square shows it reflected.
                let square = RgbImage::from_fn(SIDE, SIDE, |cx, cy| {
                    *crop.get_pixel(reflected(cx, across), reflected(cy, down))
                });
                let holes = GrayImage::from_fn(SIDE, SIDE, |cx, cy| {
                    *hole.get_pixel(reflected(cx, across), reflected(cy, down))
                });
                let made = crate::torch::inference(|| self.redraw(&square, &holes))?;
                if (across, down) == (width, height) {
                    return Ok(imageops::crop_imm(&made, 0, 0, width, height).to_image());
                }
                for (cx, cy, pixel) in hole.enumerate_pixels() {
                    if pixel.0[0] != 0 {
                        drawn.put_pixel(x + cx, y + cy, *made.get_pixel(cx, cy));
                        left.put_pixel(x + cx, y + cy, Luma([0]));
                    }
                }
            }
        }
        Ok(drawn)
    }

    /// Upstream's `_denoise_steps` on a square, decoded.
    fn redraw(&self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
        let side = i64::from(SIDE);
        let image = Tensor::from_slice(image.as_raw())?
            .view([side, side, 3])?
            .to(self.device)?
            .permute([2, 0, 1])?
            .unsqueeze(0)?
            .to_kind(Kind::Float)?
            .div_scalar(127.5)?
            .sub_scalar(1.0, 1.0)?;
        let mask = Tensor::from_slice(mask.as_raw())?
            .view([1, 1, side, side])?
            .to(self.device)?
            .gt_scalar(0.0)?
            .to_kind(Kind::Float)?;
        let kept = mask.ones_like(None, None)?.sub_tensor(&mask, 1)?;
        let encode = |image: &Tensor| self.encoder.forward(&[&image.to_kind(self.kind)?]);
        let clean = encode(&image)?.to_kind(Kind::Float)?;
        let masked = encode(&image.mul_tensor(&kept)?)?;
        // Upstream samples the mask at the nearest pixel, where thin strokes
        // vanish; Axis Studio sets each latent any masked pixel falls in.
        let small = mask
            .max_pool2d([8, 8], [8, 8], [0, 0], [1, 1], false)?
            .to_kind(self.kind)?;

        let kept = signal();
        let stride = TRAINED / STEPS;
        let steps: Vec<usize> = (0..STEPS - 1).rev().map(|step| step * stride).collect();
        // Drawn on the CPU, so a page comes out the same on any device.
        let generator = Generator::new(Device::Cpu)?;
        generator.set_seed(0)?;
        let normal = |size: [i64; 4]| {
            Tensor::randn_generator(size, Some(&generator), (Kind::Float, Device::Cpu))
        };
        let noise = normal([1, 4, side / 8, side / 8])?
            .add_tensor(&normal([1, 4, 1, 1])?, NOISE_OFFSET)?
            .to(self.device)?;
        let mut latents = mix(&clean, kept[steps[0]], &noise)?;
        let tokens = |from: i64| {
            let ids: Vec<i64> = (from..from + 10).collect();
            Tensor::from_slice(&ids)?.view([1, 10])?.to(self.device)
        };
        let (unconditional, conditional) = (tokens(10)?, tokens(0)?);
        for step in steps {
            let input = Tensor::cat(
                &[
                    latents.to_kind(self.kind)?,
                    small.shallow_clone(),
                    masked.shallow_clone(),
                ],
                1,
            )?;
            let time = Tensor::from_slice(&[step as i64])?.to(self.device)?;
            let predict = |tokens: &Tensor| -> Result<Tensor> {
                Ok(self
                    .unet
                    .forward(&[&input, &time, tokens])?
                    .to_kind(Kind::Float)?)
            };
            let (free, guided) = (predict(&unconditional)?, predict(&conditional)?);
            let noise = free.add_tensor(&guided.sub_tensor(&free, 1)?, GUIDANCE)?;
            let clean = latents
                .sub_tensor(&noise, (1.0 - kept[step]).sqrt())?
                .div_scalar(kept[step].sqrt())?;
            // The last step ends on the clean image, `set_alpha_to_one`.
            let next = step.checked_sub(stride).map_or(1.0, |next| kept[next]);
            latents = mix(&clean, next, &noise)?;
        }
        let pixels = self
            .decoder
            .forward(&[&latents.to_kind(self.kind)?])?
            .to_kind(Kind::Float)?
            .add_scalar(1.0, 1.0)?
            .mul_scalar(127.5)?
            .round()?
            .clamp(Some(0.0.into()), Some(255.0.into()))?
            .to_kind(Kind::Uint8)?
            .squeeze_dim(0)?
            .permute([1, 2, 0])?
            .contiguous(koharu_torch::MemoryFormat::Contiguous)?
            .reshape([-1])?;
        let pixels = Vec::<u8>::try_from(&pixels)?;
        Ok(RgbImage::from_raw(SIDE, SIDE, pixels).expect("a square of pixels"))
    }
}

/// `clean` with `noise` over it, `kept` of its variance left.
fn mix(clean: &Tensor, kept: f64, noise: &Tensor) -> koharu_torch::Result<Tensor> {
    clean
        .mul_scalar(kept.sqrt())?
        .add_tensor(noise, (1.0 - kept).sqrt())
}

/// `DDIMScheduler.alphas_cumprod`: the variance the image keeps by each step.
fn signal() -> Vec<f64> {
    let [first, last] = BETAS.map(f64::sqrt);
    (0..TRAINED)
        .scan(1.0, |kept, step| {
            let root = first + (last - first) * step as f64 / (TRAINED - 1) as f64;
            *kept *= 1.0 - root * root;
            Some(*kept)
        })
        .collect()
}

/// Where squares start along `length`, the last ending on its edge.
fn starts(length: u32) -> impl Iterator<Item = u32> {
    let last = length.saturating_sub(SIDE);
    (0..last).step_by(STRIDE).chain([last])
}

/// The pixel that `at` past the edge of `length` mirrors.
fn reflected(at: u32, length: u32) -> u32 {
    if length == 1 {
        return 0;
    }
    let at = at % (2 * (length - 1));
    at.min(2 * (length - 1) - at)
}
