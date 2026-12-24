//! Captured frames into the fixed-size output slots, and the D3D11 video
//! processor that scales them (#240).
//!
//! Two pieces, deliberately separate:
//!
//! - [`Processor`] is the video processor and nothing else: one BGRA input
//!   size, one output size and format, and a blit of a source rectangle into
//!   a destination rectangle with everything outside it cleared to black. It
//!   knows nothing about WGC. `convert.rs` (#239) reuses it for BGRA → NV12,
//!   which is the same blit with an NV12 output format and BT.709 studio-range
//!   colour spaces ([`Processor::new`] sets them for any YUV output).
//! - [`Fitter`] is the capture's policy: [`fit::place`] decides, per frame,
//!   whether it is a plain copy (the window is the size the encoder was set
//!   up for), a scale (it is not), or nothing (a minimised window). It owns
//!   the `Processor` and builds it only when a resize first needs it.
//!
//! **Everything here runs on the session's device and immediate context**,
//! which the encoder shares through the DXGI device manager; the device is
//! multithread-protected (`device.rs`), and that covers the video context too.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR,
    D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11RenderTargetView,
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::device::Device;
use crate::recorder::own::fit::{self, Insets, Placement, Rect, Size};
use crate::{info, warn};

/// How many size changes one recording logs before it stops saying so. A
/// drag of a windowed border is a new size every frame for as long as the
/// drag lasts; the first few say what happened, the rest are noise.
const SIZE_LINES: u32 = 12;

/// A texture's width and height.
pub fn texture_size(texture: &ID3D11Texture2D) -> Size {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `texture` is live and `desc` is a live out-parameter.
    unsafe { texture.GetDesc(&mut desc) };
    Size::new(desc.Width, desc.Height)
}

/// Clears `texture` to opaque black. The texture must have been created with
/// `D3D11_BIND_RENDER_TARGET`, as the slots are.
pub fn fill_black(device: &Device, texture: &ID3D11Texture2D) -> Result<(), String> {
    let mut view: Option<ID3D11RenderTargetView> = None;
    // SAFETY: `texture` is live on this device and is a render target; the
    // default view covers mip 0 in the texture's own format.
    unsafe {
        device
            .device
            .CreateRenderTargetView(texture, None, Some(&mut view))
    }
    .map_err(|e| format!("CreateRenderTargetView failed: {e}"))?;
    let view = view.ok_or("CreateRenderTargetView returned nothing")?;
    // SAFETY: `view` is live on this device's immediate context.
    unsafe {
        device
            .context
            .ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0])
    };
    Ok(())
}

fn to_rect(r: Rect) -> RECT {
    RECT {
        left: r.left as i32,
        top: r.top as i32,
        right: r.right() as i32,
        bottom: r.bottom() as i32,
    }
}

// --- The video processor -------------------------------------------------------

/// The D3D11 video processor, set up for one input size, one output size and
/// one output format.
///
/// A size change means a new `Processor`: the enumerator it is built from is
/// described by both sizes, and drivers are entitled to size their internal
/// surfaces from that description.
pub struct Processor {
    video_device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: Size,
    output: Size,
    /// One input view per source texture: the fitter's one staging copy, or
    /// each of the slots `convert.rs` reads.
    input_views: Vec<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    /// One output view per target texture, which is one per slot.
    output_views: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
}

impl Processor {
    /// A processor reading BGRA textures of `input` and writing textures of
    /// `output` in `format`. Fails if the device has no video processor, or
    /// has one that cannot read BGRA or write `format`.
    pub fn new(
        device: &Device,
        input: Size,
        output: Size,
        format: DXGI_FORMAT,
    ) -> Result<Processor, String> {
        if input.is_empty() || output.is_empty() {
            return Err(format!("no video processor for {input:?} into {output:?}"));
        }
        let video_device: ID3D11VideoDevice = device
            .device
            .cast()
            .map_err(|e| format!("the device has no video support (ID3D11VideoDevice): {e}"))?;
        let context: ID3D11VideoContext = device
            .context
            .cast()
            .map_err(|e| format!("the context has no ID3D11VideoContext: {e}"))?;
        let rate = DXGI_RATIONAL {
            Numerator: super::session::FPS,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.width,
            InputHeight: input.height,
            OutputFrameRate: rate,
            OutputWidth: output.width,
            OutputHeight: output.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: `desc` is a complete, live descriptor.
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc) }
            .map_err(|e| format!("CreateVideoProcessorEnumerator failed: {e}"))?;
        for (fmt, flag, what) in [
            (
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
                "read BGRA",
            ),
            (
                format,
                D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
                "write the output format",
            ),
        ] {
            // SAFETY: `enumerator` is live.
            let support = unsafe { enumerator.CheckVideoProcessorFormat(fmt) }
                .map_err(|e| format!("CheckVideoProcessorFormat({fmt:?}) failed: {e}"))?;
            if support & flag.0 as u32 == 0 {
                return Err(format!("the video processor cannot {what} ({fmt:?})"));
            }
        }
        // SAFETY: `enumerator` is live; rate conversion 0 is the one every
        // processor has, and no conversion is asked for.
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|e| format!("CreateVideoProcessor failed: {e}"))?;

        // The state that does not change blit to blit. Progressive in,
        // nothing "improved" by the driver (auto processing is its own
        // sharpening and denoising), and opaque black wherever the stream
        // does not reach: that is the bars.
        // SAFETY (each): `processor` is live and was made by this video
        // device; stream 0 is its only stream.
        unsafe {
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            )
        };
        // SAFETY: as above.
        unsafe { context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false) };
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        // SAFETY: as above; `black` is live for the call.
        unsafe { context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black) };
        // No target rectangle: the whole output surface is the target, so the
        // background fills all of it the stream does not cover.
        // SAFETY: as above.
        unsafe { context.VideoProcessorSetOutputTargetRect(&processor, false, None) };
        if format == DXGI_FORMAT_NV12 {
            set_bt709(&context, &processor);
        }

        Ok(Processor {
            video_device,
            context,
            enumerator,
            processor,
            input,
            output,
            input_views: Vec::new(),
            output_views: Vec::new(),
        })
    }

    /// The input size this processor was built for.
    pub fn input(&self) -> Size {
        self.input
    }

    /// Scales `from` of `source` into `to` of `target`, and clears the rest
    /// of `target` to black. `source` must be `input`-sized BGRA, `target`
    /// `output`-sized in the output format, both on this device, and `target`
    /// a render target.
    pub fn blit(
        &mut self,
        source: &ID3D11Texture2D,
        from: Rect,
        target: &ID3D11Texture2D,
        to: Rect,
    ) -> Result<(), String> {
        if from.right() > self.input.width
            || from.bottom() > self.input.height
            || to.right() > self.output.width
            || to.bottom() > self.output.height
        {
            return Err(format!(
                "blit out of bounds: {from:?} of {:?} into {to:?} of {:?}",
                self.input, self.output
            ));
        }
        let input = self.input_view(source)?;
        let output = self.output_view(target)?;
        let (from, to) = (to_rect(from), to_rect(to));
        // SAFETY (both): `processor` is live; stream 0; the rectangles lie
        // within the input and output sizes (checked above).
        unsafe {
            self.context
                .VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&from))
        };
        // SAFETY: as above.
        unsafe {
            self.context
                .VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&to))
        };
        let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        }];
        // SAFETY: the processor, the output view and the one stream's input
        // view are live on this device; no past or future frames.
        let result = unsafe {
            self.context
                .VideoProcessorBlt(&self.processor, &output, 0, &streams)
        };
        // The stream held its own reference to the input view; give it back.
        let [stream] = streams;
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        result.map_err(|e| format!("VideoProcessorBlt failed: {e}"))
    }

    fn input_view(
        &mut self,
        source: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorInputView, String> {
        if let Some((_, view)) = self.input_views.iter().find(|(t, _)| t == source) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut view: Option<ID3D11VideoProcessorInputView> = None;
        // SAFETY: `source` and the enumerator are live on this device; `desc`
        // is complete; `view` is a live out-parameter.
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                source,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .map_err(|e| format!("CreateVideoProcessorInputView failed: {e}"))?;
        let view = view.ok_or("CreateVideoProcessorInputView returned nothing")?;
        // Bounded as the output views are, for a caller handing over new
        // textures.
        if self.input_views.len() >= 32 {
            self.input_views.clear();
        }
        self.input_views.push((source.clone(), view.clone()));
        Ok(view)
    }

    fn output_view(
        &mut self,
        target: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorOutputView, String> {
        if let Some((_, view)) = self.output_views.iter().find(|(t, _)| t == target) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view: Option<ID3D11VideoProcessorOutputView> = None;
        // SAFETY: `target` and the enumerator are live on this device; `desc`
        // is complete; `view` is a live out-parameter.
        unsafe {
            self.video_device.CreateVideoProcessorOutputView(
                target,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .map_err(|e| format!("CreateVideoProcessorOutputView failed: {e}"))?;
        let view = view.ok_or("CreateVideoProcessorOutputView returned nothing")?;
        // The slots, and the NV12 texture beside each, number at most
        // `slots::CEILING`, which is this bound, so a pool at its ceiling
        // still fits; the bound is for a caller that keeps handing over new
        // textures.
        if self.output_views.len() >= 32 {
            self.output_views.clear();
        }
        self.output_views.push((target.clone(), view.clone()));
        Ok(view)
    }
}

/// Tells `processor` that its input is full-range sRGB and its output
/// BT.709 studio range (Y 16-235), the colour space an H.264 file is read as
/// when it says nothing else, and what the encoder's media types declare
/// (`h264.rs`). Left to the driver, the output range is its choice, and a full-range picture read as studio range looks crushed,
/// one the other way round washed out.
///
/// `ID3D11VideoContext1`'s DXGI colour spaces where the driver has it
/// (Windows 10 on), the older bitfield otherwise: bit 2 selects the BT.709
/// matrix and bits 4-5 the nominal range, 1 being 16-235.
fn set_bt709(context: &ID3D11VideoContext, processor: &ID3D11VideoProcessor) {
    if let Ok(context1) = context.cast::<ID3D11VideoContext1>() {
        // SAFETY (both): `processor` is live and was made on this context's
        // device; stream 0 is its only stream.
        unsafe {
            context1.VideoProcessorSetStreamColorSpace1(
                processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            )
        };
        // SAFETY: as above.
        unsafe {
            context1.VideoProcessorSetOutputColorSpace1(
                processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            )
        };
        return;
    }
    // Usage 0 (playback), RGB_Range 0 (full), for the BGRA input.
    let input = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
    // YCbCr_Matrix 1 (BT.709) and Nominal_Range 1 (16-235).
    let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        _bitfield: (1 << 2) | (1 << 4),
    };
    // SAFETY (both): as above; each colour space is live for its call.
    unsafe { context.VideoProcessorSetStreamColorSpace(processor, 0, &input) };
    // SAFETY: as above.
    unsafe { context.VideoProcessorSetOutputColorSpace(processor, &output) };
}

// --- The capture's policy --------------------------------------------------

/// What [`Fitter::place`] did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    /// Copied: the content is the output's size.
    Copied,
    /// Scaled into the output, letterboxed.
    Scaled,
    /// Scaled could not be, so copied from the top-left over black: a window
    /// that grew is cropped, one that shrank sits in a black frame. What the
    /// backend falls back to when the device has no usable video processor.
    Cropped,
    /// Not used; the slot is untouched and the tick repeats the last frame.
    Skipped,
}

/// Puts WGC's frames into output slots of one fixed size, following the game
/// window through resizes (see `fit`).
pub struct Fitter {
    output: Size,
    /// The game window's frame, taken off every frame so only its client
    /// area is recorded (`fit::source_rect`, #314). `None` for a window with
    /// no frame, which is borderless and fullscreen.
    insets: Option<Insets>,
    /// Our own copy of a frame that needs scaling, at the frame's texture
    /// size. The video processor reads this, never WGC's texture: WGC's pool
    /// is recreated on a resize and recycles its buffers as soon as a frame
    /// is dropped, while this is ours, stable, and one input view serves it.
    staging: Option<ID3D11Texture2D>,
    processor: Option<Processor>,
    /// Why the video processor could not be built, once it has failed; the
    /// fallback is then [`Placed::Cropped`] for the rest of the recording.
    unavailable: Option<String>,
    /// The last content size seen, for the log.
    last: Option<Size>,
    lines: u32,
    /// Whether a frame too small to be a picture has been logged yet.
    tiny_logged: bool,
}

impl Fitter {
    pub fn new(output: Size) -> Fitter {
        Fitter {
            output,
            insets: None,
            staging: None,
            processor: None,
            unavailable: None,
            last: None,
            lines: 0,
            tiny_logged: false,
        }
    }

    /// A fitter whose video processor has already failed, so a resize takes
    /// the crop fallback: the one path a device with a video processor never
    /// reaches on its own.
    #[cfg(test)]
    pub fn cropping(output: Size, why: &str) -> Fitter {
        Fitter {
            unavailable: Some(why.to_string()),
            ..Fitter::new(output)
        }
    }

    /// The window frame to take off every frame from now on (see
    /// `fit::client_insets`), as the session last measured it.
    pub fn set_insets(&mut self, insets: Option<Insets>) {
        self.insets = insets;
    }

    /// Puts `source`, whose picture is the top-left `content` of it less the
    /// window's frame ([`Fitter::set_insets`]), into `slot`, which is
    /// output-sized. [`Placed::Skipped`] leaves the slot as it was.
    pub fn place(
        &mut self,
        device: &Device,
        source: &ID3D11Texture2D,
        content: Size,
        slot: &ID3D11Texture2D,
    ) -> Result<Placed, String> {
        let texture = texture_size(source);
        let from = fit::source_rect(content, self.insets);
        let placement = fit::place(from, texture, self.output);
        self.note(from.size(), placement);
        match placement {
            Placement::Skip => Ok(Placed::Skipped),
            Placement::Copy => {
                copy_region(device, slot, source, from, self.output);
                Ok(Placed::Copied)
            }
            Placement::Scale(to) => {
                if self.unavailable.is_none() {
                    match self.scale(device, source, texture, from, slot, to) {
                        Ok(()) => return Ok(Placed::Scaled),
                        // A lost device is not the processor's fault: the
                        // session's loop sees it and ends the recording.
                        Err(e) if super::device::removed(device).is_some() => return Err(e),
                        Err(e) => {
                            warn!(
                                "recorder",
                                "own backend: cannot scale a resized window ({e}); cropping \
                                 instead for the rest of this recording"
                            );
                            self.unavailable = Some(e);
                            self.processor = None;
                            self.staging = None;
                        }
                    }
                }
                fill_black(device, slot)?;
                let w = from.width.min(self.output.width);
                let h = from.height.min(self.output.height);
                copy_region(device, slot, source, from, Size::new(w, h));
                Ok(Placed::Cropped)
            }
        }
    }

    fn scale(
        &mut self,
        device: &Device,
        source: &ID3D11Texture2D,
        texture: Size,
        from: Rect,
        slot: &ID3D11Texture2D,
        to: Rect,
    ) -> Result<(), String> {
        let staging = match &self.staging {
            Some(staging) if texture_size(staging) == texture => staging.clone(),
            _ => {
                let staging = create_bgra(device, texture)?;
                self.staging = Some(staging.clone());
                staging
            }
        };
        // SAFETY: both textures are live on this device, the same size and
        // the same format (both BGRA; the staging copy is made from the
        // source's size above).
        unsafe { device.context.CopyResource(&staging, source) };
        if self.processor.as_ref().is_none_or(|p| p.input() != texture) {
            self.processor = None;
            self.processor = Some(Processor::new(
                device,
                texture,
                self.output,
                DXGI_FORMAT_B8G8R8A8_UNORM,
            )?);
        }
        let processor = self.processor.as_mut().expect("just built");
        processor.blit(&staging, from, slot, to)
    }

    /// Logs a change of content size, up to [`SIZE_LINES`] times.
    ///
    /// A frame too small to be a picture (`fit::MIN_CONTENT`) is the window
    /// being minimised or alt-tabbed away from, not a new size: it is logged
    /// once per recording, does not count against the budget, and does not
    /// become the size the next frame is compared with, so the window coming
    /// back at the size it had is not a change either.
    fn note(&mut self, content: Size, placement: Placement) {
        if content.is_too_small() {
            if !self.tiny_logged && !content.is_empty() {
                self.tiny_logged = true;
                info!(
                    "recorder",
                    "own backend: the game window sent a {}x{} frame (minimised or alt-tabbed \
                     away); holding the last picture until it has one again (not logged again)",
                    content.width,
                    content.height
                );
            }
            return;
        }
        if self.last == Some(content) {
            return;
        }
        let first = self.last.is_none();
        self.last = Some(content);
        if first && placement == Placement::Copy {
            return;
        }
        self.lines += 1;
        if self.lines > SIZE_LINES {
            return;
        }
        let what = match placement {
            Placement::Copy => "copied as is".to_string(),
            // With the processor already found unavailable, a scale is a crop.
            Placement::Scale(_) if self.unavailable.is_some() => {
                "cropped from the top-left over black (no video processor to scale it)".to_string()
            }
            Placement::Scale(r) => format!(
                "scaled to {}x{} at ({}, {}), black around it",
                r.width, r.height, r.left, r.top
            ),
            Placement::Skip => "skipped until WGC catches up".to_string(),
        };
        let (w, h) = (self.output.width, self.output.height);
        info!(
            "recorder",
            "own backend: the game window's picture is now {}x{}; into the {w}x{h} recording it is \
             {what}{}",
            content.width,
            content.height,
            if self.lines == SIZE_LINES {
                " (further size changes are not logged)"
            } else {
                ""
            }
        );
    }
}

/// Copies `size` of `source`, from `from`'s top-left corner, into the
/// top-left of `slot`. The caller keeps the region within both.
fn copy_region(
    device: &Device,
    slot: &ID3D11Texture2D,
    source: &ID3D11Texture2D,
    from: Rect,
    size: Size,
) {
    let region = D3D11_BOX {
        left: from.left,
        top: from.top,
        front: 0,
        right: from.left + size.width,
        bottom: from.top + size.height,
        back: 1,
    };
    // SAFETY: both textures are live on this device and share a format, and
    // the box lies within both: `fit::place` checked `from` against the
    // source texture, `size` is no larger than `from`, and it is at most the
    // output's, which is the slot's.
    unsafe {
        device
            .context
            .CopySubresourceRegion(slot, 0, 0, 0, 0, source, 0, Some(&region))
    };
}

/// A default-usage BGRA texture the video processor can read and write.
pub fn create_bgra(device: &Device, size: Size) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: `desc` is a live, fully initialised descriptor; no initial data.
    unsafe {
        device
            .device
            .CreateTexture2D(&desc, None, Some(&mut texture))
    }
    .map_err(|e| format!("CreateTexture2D failed: {e}"))?;
    texture.ok_or_else(|| "CreateTexture2D returned nothing".to_string())
}
