//! Media Foundation objects live and die on the decode thread. Only packed NV12 crosses threads.
pub use super::obs_queue::Frame;
use super::{
    super::video_stream::Unit,
    obs_queue::{fit, Nv12, Queue, SIZE},
};
use ::windows::{
    core::{w, Interface, GUID, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*},
        Media::MediaFoundation::*,
        System::{Com::*, Memory::*, Performance::*, Registry::*},
    },
};
use anyhow::{bail, ensure, Context, Result};
use std::{mem::ManuallyDrop, ptr};

const NAME: PCWSTR = w!("OBSVirtualCamVideo");
const H264: GUID = GUID::from_u128(0x62ce7e72_4c71_4d20_b15d_452831a87d9d);
fn unused(name: PCWSTR) -> Result<()> {
    unsafe {
        match OpenFileMappingW(FILE_MAP_READ.0, false, name) {
            Ok(h) => {
                let _ = CloseHandle(h);
                bail!("VCAM_BUSY")
            }
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
            Err(_) => bail!("VCAM_ACCESS_DENIED"),
        }
    }
}
pub fn probe() -> Result<()> {
    unsafe {
        let mut path = [0u16; 1024];
        let mut size = size_of_val(&path) as u32;
        let key = w!("CLSID\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}\\InprocServer32");
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            key,
            PCWSTR::null(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .context("VCAM_MISSING")?;
        let file = String::from_utf16_lossy(
            &path[..path.iter().position(|c| *c == 0).unwrap_or(path.len())],
        );
        ensure!(std::path::Path::new(&file).is_file(), "VCAM_MISSING");
        let _runtime = Runtime::start()?;
        let _: IMFTransform = CoCreateInstance(&H264, None, CLSCTX_INPROC_SERVER)
            .context("VIDEO_DECODER_UNAVAILABLE")?;
    }
    unused(NAME)
}
pub struct Sink {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    queue: Queue,
    freq: i64,
    ready: bool,
}
impl Sink {
    pub fn open(_: u32, _: bool) -> Result<Self> {
        Self::create(NAME)
    }
    fn create(name: PCWSTR) -> Result<Self> {
        unused(name)?;
        unsafe {
            let mut freq = 0;
            QueryPerformanceFrequency(&mut freq)?;
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                SIZE as u32,
                name,
            )
            .context("VCAM_ACCESS_DENIED")?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                bail!("VCAM_BUSY");
            }
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                bail!("VCAM_ACCESS_DENIED");
            }
            let queue = Queue::init(view.Value.cast());
            Ok(Self {
                handle,
                view,
                queue,
                freq,
                ready: false,
            })
        }
    }
    pub fn push(&mut self, f: &Frame) -> Result<bool> {
        ensure!(!self.view.Value.is_null(), "VCAM_MISSING");
        let mut tick = 0;
        unsafe {
            QueryPerformanceCounter(&mut tick)?;
        }
        let ns = (tick as u128 * 1_000_000_000 / self.freq as u128) as u64;
        self.queue.write(&f.0, ns)?;
        self.ready = true;
        Ok(true)
    }
    pub fn healthy(&mut self) -> Result<bool> {
        Ok(self.ready)
    }
    pub fn close(&mut self) -> Result<()> {
        if !self.view.Value.is_null() {
            self.queue.stop();
            let view = std::mem::take(&mut self.view);
            unsafe {
                let unmap = UnmapViewOfFile(view);
                let close = CloseHandle(self.handle);
                unmap?;
                close?;
            }
        }
        Ok(())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

struct Runtime;
impl Runtime {
    fn start() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(e).context("VIDEO_DECODER_UNAVAILABLE");
            }
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}
unsafe fn device() -> Result<IMFDXGIDeviceManager> {
    let mut dev = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        None,
        D3D11_SDK_VERSION,
        Some(&mut dev),
        None,
        None,
    )?;
    let dev = dev.context("D3D11")?;
    let _ = dev
        .cast::<ID3D11Multithread>()?
        .SetMultithreadProtected(true);
    let mut manager = None;
    let mut token = 0;
    MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
    let manager = manager.context("DXGI")?;
    manager.ResetDevice(&dev, token)?;
    Ok(manager)
}
unsafe fn media(subtype: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
    let ty = MFCreateMediaType()?;
    ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    ty.SetGUID(&MF_MT_SUBTYPE, subtype)?;
    ty.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
    ty.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
    ty.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
    ty.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    if *subtype == MFVideoFormat_NV12 {
        ty.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        ty.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        ty.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        ty.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    }
    Ok(ty)
}
unsafe fn input(u: &Unit, fps: u32) -> Result<IMFSample> {
    let s = MFCreateSample()?;
    let b = MFCreateMemoryBuffer(u.data.len() as u32)?;
    let mut p = ptr::null_mut();
    b.Lock(&mut p, None, None)?;
    ptr::copy_nonoverlapping(u.data.as_ptr(), p, u.data.len());
    b.Unlock()?;
    b.SetCurrentLength(u.data.len() as u32)?;
    s.AddBuffer(&b)?;
    s.SetSampleTime(u.pts * 10)?;
    s.SetSampleDuration(10_000_000 / fps as i64)?;
    if u.key {
        s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
    }
    if u.pts == 0 {
        s.SetUINT32(&MFSampleExtension_Discontinuity, 1)?;
    }
    Ok(s)
}
struct Transform {
    m: IMFTransform,
    kind: GUID,
    changed: bool,
}
impl Transform {
    unsafe fn new(
        kind: GUID,
        manager: Option<&IMFDXGIDeviceManager>,
        ty: &IMFMediaType,
        out: Option<&IMFMediaType>,
    ) -> Result<Self> {
        let m: IMFTransform = CoCreateInstance(&kind, None, CLSCTX_INPROC_SERVER)?;
        let attrs = m.GetAttributes()?;
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
        if let Some(dx) = manager {
            ensure!(attrs.GetUINT32(&MF_SA_D3D11_AWARE)? != 0, "D3D11");
            m.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, dx.as_raw() as usize)?;
        }
        m.SetInputType(0, ty, 0)?;
        let mut t = Self {
            m,
            kind,
            changed: false,
        };
        if let Some(out) = out {
            t.m.SetOutputType(0, out, 0)?
        } else {
            t.negotiate()?;
        }
        t.m.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        t.m.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(t)
    }
    unsafe fn negotiate(&mut self) -> Result<()> {
        ensure!(self.kind == H264, "VIDEO_PROCESS_FAILED");
        for i in 0..64 {
            let t = self.m.GetOutputAvailableType(0, i)?;
            if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                let transfer = t.GetUINT32(&MF_MT_TRANSFER_FUNCTION).unwrap_or(0);
                let matrix = t.GetUINT32(&MF_MT_YUV_MATRIX).unwrap_or(0);
                ensure!(
                    transfer != MFVideoTransFunc_2084.0 as u32
                        && transfer != MFVideoTransFunc_HLG.0 as u32
                        && t.GetUINT32(&MF_MT_VIDEO_PRIMARIES).unwrap_or(0)
                            != MFVideoPrimaries_BT2020.0 as u32
                        && matrix != MFVideoTransferMatrix_BT2020_10.0 as u32
                        && matrix != MFVideoTransferMatrix_BT2020_12.0 as u32,
                    "VIDEO_COLOR_UNSUPPORTED"
                );
                self.m.SetOutputType(0, &t, 0)?;
                self.changed = true;
                return Ok(());
            }
        }
        bail!("VIDEO_FORMAT_UNSUPPORTED")
    }
    unsafe fn process(&mut self, s: &IMFSample) -> Result<Option<IMFSample>> {
        let mut accepted = false;
        let mut latest = None;
        for _ in 0..64 {
            if !accepted {
                match self.m.ProcessInput(0, s, 0) {
                    Ok(()) => accepted = true,
                    Err(e) if e.code() == MF_E_NOTACCEPTING => {}
                    Err(e) => return Err(e.into()),
                }
            }
            let info = self.m.GetOutputStreamInfo(0)?;
            let mut buf = MFT_OUTPUT_DATA_BUFFER::default();
            if info.dwFlags
                & ((MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32)
                == 0
            {
                ensure!(
                    info.cbSize > 0 && info.cbSize <= 64 * 1024 * 1024,
                    "VIDEO_PROCESS_FAILED"
                );
                let sample = MFCreateSample()?;
                let b =
                    MFCreateAlignedMemoryBuffer(info.cbSize, info.cbAlignment.saturating_sub(1))?;
                sample.AddBuffer(&b)?;
                buf.pSample = ManuallyDrop::new(Some(sample));
            }
            let result = self
                .m
                .ProcessOutput(0, std::slice::from_mut(&mut buf), &mut 0);
            let sample = ManuallyDrop::take(&mut buf.pSample);
            ManuallyDrop::drop(&mut buf.pEvents);
            match result {
                Ok(()) => {
                    if sample.is_some()
                        && buf.dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32 == 0
                    {
                        latest = sample;
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT && accepted => {
                    return Ok(latest)
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.negotiate()?;
                    latest = None;
                }
                Err(e) => return Err(e.into()),
            }
        }
        bail!("VIDEO_DECODE_FAILED")
    }
}
impl Drop for Transform {
    fn drop(&mut self) {
        unsafe {
            for msg in [
                MFT_MESSAGE_COMMAND_FLUSH,
                MFT_MESSAGE_NOTIFY_END_STREAMING,
                MFT_MESSAGE_SET_D3D_MANAGER,
            ] {
                let _ = self.m.ProcessMessage(msg, 0);
            }
        }
    }
}
// IMF2DBuffer normalizes a texture's pitch and subresource into a contiguous system copy.
unsafe fn pixels(
    s: &IMFSample,
    ty: &IMFMediaType,
    visible: (usize, usize),
    rotation: u16,
) -> Result<Frame> {
    let size = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
    let (w, h) = ((size >> 32) as usize, size as u32 as usize);
    ensure!(
        w >= visible.0 && h >= visible.1 && w <= 4096 && h <= 4096,
        "VIDEO_FORMAT_UNSUPPORTED"
    );
    let b = s.GetBufferByIndex(0)?;
    let (data, stride) = if let Ok(two) = b.cast::<IMF2DBuffer>() {
        let len = two.GetContiguousLength()? as usize;
        ensure!(len <= 64 * 1024 * 1024, "VIDEO_PROCESS_FAILED");
        let mut bytes = vec![0; len];
        two.ContiguousCopyTo(&mut bytes)?;
        (bytes, w)
    } else {
        let b = s.ConvertToContiguousBuffer()?;
        let n = b.GetCurrentLength()? as usize;
        ensure!(n > 0 && n <= 64 * 1024 * 1024, "VIDEO_PROCESS_FAILED");
        let mut p = ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        let bytes = std::slice::from_raw_parts(p, n).to_vec();
        b.Unlock()?;
        (
            bytes,
            ty.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(w as u32) as usize,
        )
    };
    ensure!(
        stride >= w && stride <= 65536 && stride * h * 3 / 2 <= data.len(),
        "VIDEO_PROCESS_FAILED"
    );
    let (y, uv) = data.split_at(stride * h);
    let full = ty.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok() == Some(MFNominalRange_0_255.0 as u32);
    let matrix = ty.GetUINT32(&MF_MT_YUV_MATRIX).unwrap_or(0);
    ensure!(
        matrix == 0 || matrix == MFVideoTransferMatrix_BT709.0 as u32,
        "VIDEO_COLOR_UNSUPPORTED"
    );
    Nv12 {
        y,
        uv,
        width: visible.0,
        height: visible.1,
        y_stride: stride,
        uv_stride: stride,
        full,
    }
    .render(rotation)
}
struct Pipeline {
    vp: Option<Transform>,
    decoder: Transform,
    manager: Option<IMFDXGIDeviceManager>,
    surface: bool,
}
impl Pipeline {
    unsafe fn new(u: &Unit, fps: u32, gpu: bool) -> Result<Self> {
        let [w, h] = u.format.size;
        ensure!(w <= 4096 && h <= 2304, "VIDEO_FORMAT_UNSUPPORTED");
        let manager = if gpu { Some(device()?) } else { None };
        let ty = media(&MFVideoFormat_H264, w, h, fps)?;
        let decoder = Transform::new(H264, manager.as_ref(), &ty, None)?;
        Ok(Self {
            vp: None,
            decoder,
            manager,
            surface: false,
        })
    }
    unsafe fn decode(&mut self, u: &Unit, fps: u32, rot: u16) -> Result<Option<Frame>> {
        let Some(decoded) = self.decoder.process(&input(u, fps)?)? else {
            return Ok(None);
        };
        let ty = self.decoder.m.GetOutputCurrentType(0)?;
        let [w, h] = u.format.size;
        let (w, h) = (w as usize, h as usize);
        let (dw, dh) = fit(w, h, rot);
        self.surface =
            self.manager.is_some() && decoded.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>().is_ok();
        if self.decoder.changed {
            self.decoder.changed = false;
            let out = media(&MFVideoFormat_NV12, dw as u32, dh as u32, fps)?;
            self.vp = Transform::new(
                CLSID_VideoProcessorMFT,
                self.manager.as_ref(),
                &ty,
                Some(&out),
            )
            .ok();
        }
        if let Some(vp) = &mut self.vp {
            match vp.process(&decoded) {
                Ok(Some(s)) => {
                    return Ok(Some(pixels(
                        &s,
                        &vp.m.GetOutputCurrentType(0)?,
                        (dw, dh),
                        rot,
                    )?))
                }
                Ok(None) => return Ok(None),
                Err(_) => self.vp = None,
            }
        }
        Ok(Some(pixels(&decoded, &ty, (w, h), rot)?))
    }
}
pub struct Decoder {
    pipeline: Pipeline,
    rotation: u16,
    fps: u32,
    waiting: bool,
    _runtime: Runtime,
}
impl Decoder {
    pub fn new(u: &Unit, rotation: u16, fps: u32, software: bool) -> Result<Self> {
        let runtime = Runtime::start()?;
        let pipeline = unsafe {
            if software {
                Pipeline::new(u, fps, false)
            } else {
                Pipeline::new(u, fps, true).or_else(|_| Pipeline::new(u, fps, false))
            }
        }
        .context("VIDEO_DECODER_UNAVAILABLE")?;
        Ok(Self {
            pipeline,
            rotation,
            fps,
            waiting: false,
            _runtime: runtime,
        })
    }
    pub fn backend(&self) -> &'static str {
        if self.pipeline.surface {
            "MF / D3D11 表面"
        } else {
            "MF / 系统内存"
        }
    }
    pub fn decode(&mut self, u: &Unit) -> Result<Option<Frame>> {
        if self.waiting && !u.key {
            return Ok(None);
        }
        self.waiting = false;
        unsafe {
            match self.pipeline.decode(u, self.fps, self.rotation) {
                Err(_) if self.pipeline.manager.is_some() => {
                    self.pipeline = Pipeline::new(u, self.fps, false)?;
                    if !u.key {
                        self.waiting = true;
                        return Ok(None);
                    }
                    self.pipeline
                        .decode(u, self.fps, self.rotation)
                        .context("VIDEO_DECODE_FAILED")
                }
                result => result.context("VIDEO_DECODE_FAILED"),
            }
        }
    }
}
#[test]
fn exclusive_test_mapping() {
    let name =
        ::windows::core::HSTRING::from(format!("Local\\PhoneCamTest-{}", std::process::id()));
    let p = PCWSTR(name.as_ptr());
    let mut s = Sink::create(p).unwrap();
    assert!(Sink::create(p).is_err());
    s.push(&Frame::black().unwrap()).unwrap();
    s.close().unwrap();
    assert!(unused(p).is_ok());
}

#[test]
fn mf_system_memory_white_idr() {
    use crate::core::video_stream::{Codec, Format};
    // A 64x64 white x264 baseline IDR, generated from lavfi color, no file or device access.
    let mut u = Unit {
        format: Format {
            codec: Codec::Avc,
            size: [64, 64],
            params: vec![],
            epoch: 1,
        },
        pts: 0,
        key: true,
        data: b"\x00\x00\x00\x01\x67\x42\xc0\x0a\xdc\x42\x6c\x05\xa8\x10\x10\x0a\
                \x00\x00\x03\x00\x02\x00\x00\x03\x00\x79\x1e\x24\x4f\
                \x00\x00\x00\x01\x68\xce\x0f\xc8\
                \x00\x00\x00\x01\x65\x88\x84\x3a\x11\x8a\x00\x02\x3d\x97\x93\x93\
                \x93\xae\xba\xeb\xae\xba\xeb\xae\xba\xeb\xc0"
            .to_vec(),
    };
    let mut decoder = Decoder::new(&u, 0, 30, true).unwrap();
    for i in 0..24 {
        u.pts = i * 33333;
        if let Some(f) = decoder.decode(&u).unwrap() {
            assert_eq!(f.0.len(), 1920 * 1080 * 3 / 2);
            assert_eq!(f.0[0], 16);
            assert!(f.0[540 * 1920 + 960] >= 225);
            return;
        }
    }
    panic!("MF did not deliver a decoded sample");
}
