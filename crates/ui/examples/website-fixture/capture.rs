use anyhow::{Context, Result, ensure};
use std::{path::Path, sync::mpsc, time::Duration};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*, Dxgi::IDXGIDevice},
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
    core::{Interface, factory},
};

pub fn save(hwnd: isize, path: &Path) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let pixels = capture(HWND(hwnd as _));
    unsafe { RoUninitialize() };
    let pixels = pixels?;
    let (width, height) = pixels.dimensions();
    let mut dark = 0;
    let mut light = 0;
    for (x, y, pixel) in pixels.enumerate_pixels() {
        if x > width / 16
            && x < width - width / 16
            && y > height / 4
            && y < height - height / 32
            && pixel[3] > 0
        {
            dark += usize::from(pixel[1] < 100);
            light += usize::from(pixel[1] > 150);
        }
    }
    ensure!(
        dark > 100 && light > 100,
        "Blank website fixture window ({width} × {height})"
    );
    pixels.save(path)?;
    Ok(())
}

fn capture(hwnd: HWND) -> Result<image::RgbaImage> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    ensure!(
        pid == std::process::id(),
        "Capture target is no longer the fixture window"
    );
    let size = item.Size()?;
    ensure!(
        size.Width > 0 && size.Height > 0,
        "Empty website fixture window"
    );
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device = device.context("No Direct3D device")?;
    let context = context.context("No Direct3D context")?;
    let dxgi: IDXGIDevice = device.cast()?;
    let surface_device: IDirect3DDevice =
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &surface_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )?;
    let (send, receive) = mpsc::sync_channel(1);
    let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
        let _ = send.try_send(());
        Ok(())
    }))?;
    let session = pool.CreateCaptureSession(&item)?;
    session.SetIsCursorCaptureEnabled(false)?;
    session.StartCapture()?;
    let arrived = receive.recv_timeout(Duration::from_secs(12));
    pool.RemoveFrameArrived(token)?;
    let frame = arrived
        .context("No Windows Graphics Capture frame arrived")
        .and_then(|_| {
            pool.TryGetNextFrame()
                .context("Could not read the window frame")
        });
    session.Close()?;
    let frame = frame?;
    let content = frame.ContentSize()?;
    ensure!(
        content == size,
        "Website fixture window changed size during capture"
    );
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    ensure!(
        desc.Width == size.Width as u32 && desc.Height == size.Height as u32,
        "Unexpected capture texture dimensions"
    );
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.MiscFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    let mut staging = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging))? };
    let staging = staging.context("No readable capture texture")?;
    let mut pixels = image::RgbaImage::new(desc.Width, desc.Height);
    unsafe {
        context.CopyResource(&staging, &texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for (y, row) in pixels.rows_mut().enumerate() {
            let start = mapped
                .pData
                .cast::<[u8; 4]>()
                .byte_add(y * mapped.RowPitch as usize);
            for (pixel, &[b, g, r, a]) in
                row.zip(std::slice::from_raw_parts(start, desc.Width as usize))
            {
                *pixel = image::Rgba([r, g, b, a]);
            }
        }
        context.Unmap(&staging, 0);
    }
    frame.Close()?;
    pool.Close()?;
    Ok(pixels)
}
