//! H.264 by the graphics card's own encoder, through Media Foundation, which every maker's driver offers.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{JoinHandle, spawn};
use std::time::Duration;

use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, Interface, PWSTR, Result};

use super::display::Size;

/// The pictures the encoder may still be reading.
const RING: usize = 6;

/// Media Foundation and Direct3D objects made here are free-threaded, which their types do not say.
struct Free<T>(T);
// SAFETY: see above; the device is told to protect itself by whoever made it.
unsafe impl<T> Send for Free<T> {}
impl<T> Free<T> {
    fn get(&self) -> &T {
        &self.0
    }
}

pub(super) struct Encoded {
    pub key: bool,
    pub seq: u32,
    /// In Annex B.
    pub data: Vec<u8>,
}

pub(super) struct Encoder {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The picture to encode, drawn into by the capture.
    pub picture: ID3D11Texture2D,
    video: ID3D11VideoContext1,
    processor: ID3D11VideoProcessor,
    from: ID3D11VideoProcessorInputView,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    maker: IMFActivate,
    transform: IMFTransform,
    api: ICodecAPI,
    needs: Receiver<()>,
    drain: Option<JoinHandle<()>>,
    size: Size,
}

fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

fn texture(
    device: &ID3D11Device,
    size: Size,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: the description is whole.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut made))? };
    made.ok_or_else(|| E_FAIL.into())
}

/// The H.264 encoders of this PC's graphics cards, the one made by `vendor` first.
fn encoders(vendor: u32) -> Result<Vec<IMFActivate>> {
    let wanted = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
    let how = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    // SAFETY: Windows gives `count` objects in memory that is freed here.
    let mut all: Vec<IMFActivate> = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            how,
            None,
            Some(&wanted),
            &mut list,
            &mut count,
        )?;
        let all = (0..count as usize)
            .filter_map(|at| (*list.add(at)).take())
            .collect();
        CoTaskMemFree(Some(list.cast()));
        all
    };
    let vendor = format!("VEN_{vendor:04X}");
    let is_its = |one: &IMFActivate| {
        let (mut text, mut len) = (PWSTR::null(), 0);
        // SAFETY: the text is freed once read.
        unsafe {
            if one
                .GetAllocatedString(&MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, &mut text, &mut len)
                .is_err()
            {
                return false;
            }
            let said = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0.cast()));
            said.eq_ignore_ascii_case(&vendor)
        }
    };
    all.sort_by_key(|one| !is_its(one));
    Ok(all)
}

impl Encoder {
    pub(super) fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        vendor: u32,
        size: Size,
        bits: u32,
        out: impl Fn(Encoded) + Send + 'static,
    ) -> Result<Self> {
        let mut why = Error::new(E_FAIL, "the graphics card has no H.264 encoder");
        for maker in encoders(vendor)? {
            // SAFETY: plain calls on the object just made.
            let started = unsafe { maker.ActivateObject::<IMFTransform>() }
                .and_then(|it| start(device, &it, size, bits).map(|()| it));
            match started {
                Ok(transform) => {
                    return Self::with(device, context, maker, transform, size, out);
                }
                Err(err) => {
                    // SAFETY: nobody uses it any more.
                    let _ = unsafe { maker.ShutdownObject() };
                    why = err;
                }
            }
        }
        Err(why)
    }

    fn with(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        maker: IMFActivate,
        transform: IMFTransform,
        size: Size,
        out: impl Fn(Encoded) + Send + 'static,
    ) -> Result<Self> {
        let picture = texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        let video_device: ID3D11VideoDevice = device.cast()?;
        let video: ID3D11VideoContext1 = context.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: size.hz,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: size.width,
            InputHeight: size.height,
            OutputFrameRate: rate,
            OutputWidth: size.width,
            OutputHeight: size.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: the views are of textures that live as long as they do.
        unsafe {
            let kinds = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&kinds, 0)?;
            video.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            video.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            // The driver's own picture improvements would only blur text.
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let whole = RECT {
                left: 0,
                top: 0,
                right: size.width as i32,
                bottom: size.height as i32,
            };
            video.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&whole));
            let view = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV::default(),
                },
            };
            let mut from = None;
            video_device.CreateVideoProcessorInputView(&picture, &kinds, &view, Some(&mut from))?;
            let mut ring = Vec::new();
            for _ in 0..RING {
                let one = texture(device, size, DXGI_FORMAT_NV12)?;
                let view = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV::default(),
                    },
                };
                let mut to = None;
                video_device.CreateVideoProcessorOutputView(&one, &kinds, &view, Some(&mut to))?;
                ring.push((one, to.ok_or(E_FAIL)?));
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let (need, needs) = channel();
            let source = Free(transform.clone());
            let drain = Some(spawn(move || drain(source.get(), &need, &out)));
            Ok(Encoder {
                device: device.clone(),
                context: context.clone(),
                picture,
                video,
                processor,
                from: from.ok_or(E_FAIL)?,
                ring,
                api: transform.cast()?,
                maker,
                transform,
                needs,
                drain,
                size,
            })
        }
    }

    pub(super) fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub(super) fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub(super) fn size(&self) -> Size {
        self.size
    }

    /// Whether it takes another picture, waited for at most `wait`.
    pub(super) fn ready(&self, wait: Duration) -> Result<bool> {
        match self.needs.recv_timeout(wait) {
            Ok(()) => Ok(true),
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => Err(Error::new(E_FAIL, "the encoder stopped")),
        }
    }

    /// Encodes what is in `picture`, after `ready` said yes.
    pub(super) fn encode(&self, seq: u32, key: bool) -> Result<()> {
        let (texture, view) = &self.ring[seq as usize % RING];
        // SAFETY: the stream's view is dropped after the call that reads it.
        unsafe {
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.from.clone())),
                ..Default::default()
            };
            let drawn = self.video.VideoProcessorBlt(
                &self.processor,
                view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            drawn?;
            if key {
                self.api
                    .SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))?;
            }
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let each = 10_000_000 / i64::from(self.size.hz);
            sample.SetSampleTime(i64::from(seq) * each)?;
            sample.SetSampleDuration(each)?;
            sample.SetUINT32(&SEQ, seq)?;
            self.transform.ProcessInput(0, &sample, 0)
        }
    }

    pub(super) fn set_bits(&self, bits: u32) {
        // One that cannot change it goes on with what it has.
        // SAFETY: a plain call.
        let _ = unsafe {
            self.api
                .SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bits))
        };
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: shutting it down ends the wait of the draining thread.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            if let Ok(all) = self.transform.cast::<IMFShutdown>() {
                let _ = all.Shutdown();
            }
            let _ = self.maker.ShutdownObject();
        }
        if let Some(drain) = self.drain.take() {
            let _ = drain.join();
        }
    }
}

/// Carries a picture's number through the encoder, where it is kept, or else its time tells it.
const SEQ: GUID = GUID::from_u128(0x3b0c_61a4_7c0e_4d5b_9f55_1b7d_9b8c_1e02);

fn start(device: &ID3D11Device, transform: &IMFTransform, size: Size, bits: u32) -> Result<()> {
    // SAFETY: plain calls; the manager keeps the device alive.
    unsafe {
        transform
            .GetAttributes()?
            .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or(E_FAIL)?;
        manager.ResetDevice(device, token)?;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        let api: ICodecAPI = transform.cast()?;
        // Each is a wish: an encoder that does not know one still encodes.
        for (what, value) in [
            (
                &CODECAPI_AVEncCommonRateControlMode,
                VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
            ),
            (&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bits)),
            (&CODECAPI_AVEncCommonBufferSize, VARIANT::from(bits / 20)),
            (&CODECAPI_AVLowLatencyMode, VARIANT::from(true)),
            (&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32)),
            // Key frames only when asked for.
            (&CODECAPI_AVEncMPVGOPSize, VARIANT::from(u32::MAX)),
        ] {
            let _ = api.SetValue(what, &value);
        }
        let (frame, rate) = (pair(size.width, size.height), pair(size.hz, 1));
        let to = MFCreateMediaType()?;
        to.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        to.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        to.SetUINT32(&MF_MT_AVG_BITRATE, bits)?;
        to.SetUINT64(&MF_MT_FRAME_SIZE, frame)?;
        to.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        to.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        to.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        colours(&to)?;
        transform.SetOutputType(0, &to, 0)?;
        let mut at = 0;
        let from = loop {
            let one = transform.GetInputAvailableType(0, at)?;
            if one.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                break one;
            }
            at += 1;
        };
        from.SetUINT64(&MF_MT_FRAME_SIZE, frame)?;
        from.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        colours(&from)?;
        transform.SetInputType(0, &from, 0)
    }
}

fn colours(kind: &IMFMediaType) -> Result<()> {
    // SAFETY: plain calls.
    unsafe {
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
    }
}

/// Passes on what the encoder has done and says when it wants more, until it is shut down.
fn drain(transform: &IMFTransform, need: &Sender<()>, out: &impl Fn(Encoded)) {
    // SAFETY: plain calls; each output's sample is taken out of its buffer once.
    unsafe {
        let Ok(events) = transform.cast::<IMFMediaEventGenerator>() else {
            return;
        };
        while let Ok(event) = events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
            let kind = event.GetType().unwrap_or_default() as i32;
            if kind == METransformNeedInput.0 {
                if need.send(()).is_err() {
                    return;
                }
            } else if kind == METransformHaveOutput.0 {
                let mut buffer = [MFT_OUTPUT_DATA_BUFFER::default()];
                let mut status = 0;
                let done = transform.ProcessOutput(0, &mut buffer, &mut status);
                let sample = ManuallyDrop::take(&mut buffer[0].pSample);
                ManuallyDrop::drop(&mut buffer[0].pEvents);
                match done {
                    Ok(()) => {
                        if let Some(done) = sample.and_then(|it| read(transform, &it).ok()) {
                            out(done);
                        }
                    }
                    Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        let kind = transform.GetOutputAvailableType(0, 0);
                        if kind
                            .and_then(|it| transform.SetOutputType(0, &it, 0))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        }
    }
}

unsafe fn read(transform: &IMFTransform, sample: &IMFSample) -> Result<Encoded> {
    // SAFETY: the buffer is locked while its bytes are copied.
    unsafe {
        let seq = match sample.GetUINT32(&SEQ) {
            Ok(seq) => seq,
            Err(_) => {
                let each = sample.GetSampleDuration()?.max(1);
                ((sample.GetSampleTime()? + each / 2) / each) as u32
            }
        };
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut bytes, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut bytes, None, Some(&mut len))?;
        let mut data = std::slice::from_raw_parts(bytes, len as usize).to_vec();
        buffer.Unlock()?;
        if key && !has_header(&data) {
            let kind = transform.GetOutputCurrentType(0)?;
            let mut header = vec![0; kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)? as usize];
            kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
            header.extend_from_slice(&data);
            data = header;
        }
        Ok(Encoded { key, seq, data })
    }
}

/// Whether the decoder finds what it has to know, the sequence parameters, among the first units.
fn has_header(data: &[u8]) -> bool {
    const SPS: u8 = 7;
    data[..data.len().min(256)]
        .windows(4)
        .any(|at| at[..3] == [0, 0, 1] && at[3] & 0x1f == SPS)
}

#[cfg(test)]
mod tests {
    use super::has_header;

    #[test]
    fn the_sequence_header_is_found_behind_either_start_code() {
        assert!(has_header(&[0, 0, 0, 1, 0x67, 100, 0, 60]));
        assert!(has_header(&[0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x67, 100]));
        assert!(!has_header(&[0, 0, 0, 1, 0x65, 1, 2, 3]));
        assert!(!has_header(&[]));
    }
}
