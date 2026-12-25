// The virtual display behind a Screen tab. Feresa's service makes the device and holds it, so the display is there
// exactly as long as the service wants it. Windows draws on it and Feresa captures it as any other display; the
// driver itself only takes each finished picture off the queue.

#define NOMINMAX
#include <windows.h>
#include <wudfwdm.h>
#include <wdf.h>
#include <iddcx.h>

#include <avrt.h>
#include <d3d11_4.h>
#include <dxgi1_6.h>
#include <wrl.h>

#include <algorithm>
#include <array>
#include <memory>
#include <new>
#include <vector>

using Microsoft::WRL::ComPtr;

namespace {

struct Mode {
    DWORD width, height, hz;
    bool operator==(const Mode&) const = default;
};

// Written by the service just before it makes the device.
constexpr wchar_t kSettings[] = L"SOFTWARE\\Feresa\\Screen";
constexpr Mode kSpare{1920, 1080, 60};

DWORD Setting(const wchar_t* name, DWORD otherwise, DWORD least, DWORD most) {
    DWORD value = 0, size = sizeof(value);
    const LSTATUS read = RegGetValueW(HKEY_LOCAL_MACHINE, kSettings, name, RRF_RT_REG_DWORD, nullptr, &value, &size);
    return read == ERROR_SUCCESS && value >= least && value <= most ? value : otherwise;
}

/** The wanted mode first, then one that every program can live with. */
std::vector<Mode> Modes() {
    const Mode wanted{Setting(L"Width", 1920, 640, 7680), Setting(L"Height", 1080, 480, 4320), Setting(L"Hz", 60, 24, 500)};
    std::vector<Mode> modes{wanted};
    if (!(wanted == kSpare)) modes.push_back(kSpare);
    return modes;
}

/** The graphics card the service captures with, so that no picture has to cross from one card to another. */
LUID WantedCard() {
    return {Setting(L"CardLow", 0, 0, MAXDWORD), static_cast<LONG>(Setting(L"CardHigh", 0, 0, MAXDWORD))};
}

constexpr std::array<BYTE, 128> Edid() {
    std::array<BYTE, 128> edid{
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
        0x19, 0x61, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00,  // maker FKA, product 1, serial 1
        0x01, 0x24, 0x01, 0x04, 0xA5, 0x3C, 0x22, 0x78,  // 2026, EDID 1.4, digital 8 bit, 60 x 34 cm, gamma 2.2
        0x07, 0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54,  // sRGB
        0x00, 0x00, 0x00,
        0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x02, 0x3A, 0x80, 0x18, 0x71, 0x38, 0x2D, 0x40, 0x58, 0x2C, 0x45, 0x00, 0x58, 0x54, 0x21, 0x00, 0x00, 0x1E,  // 1080p60
        0x00, 0x00, 0x00, 0xFC, 0x00, 'F', 'e', 'r', 'e', 's', 'a', '\n', ' ', ' ', ' ', ' ', ' ', ' ',
        0x00, 0x00, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0x00, 0x00, 0x00, 0x10, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    };
    BYTE sum = 0;
    for (size_t at = 0; at < 127; ++at) sum = static_cast<BYTE>(sum + edid[at]);
    edid[127] = static_cast<BYTE>(0 - sum);
    return edid;
}
constexpr std::array<BYTE, 128> kEdid = Edid();

DISPLAYCONFIG_VIDEO_SIGNAL_INFO Signal(const Mode& mode, UINT32 divider) {
    DISPLAYCONFIG_VIDEO_SIGNAL_INFO signal{};
    signal.totalSize = signal.activeSize = {mode.width, mode.height};
    signal.AdditionalSignalInfo.vSyncFreqDivider = divider;
    signal.AdditionalSignalInfo.videoStandard = 255;
    signal.vSyncFreq = {mode.hz, 1};
    signal.hSyncFreq = {mode.hz * mode.height, 1};
    signal.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
    signal.pixelRate = UINT64{mode.hz} * mode.width * mode.height;
    return signal;
}

/** Takes the pictures of one swap chain until it is let go. */
class Pictures {
public:
    Pictures(IDDCX_SWAPCHAIN chain, ComPtr<ID3D11Device> device, HANDLE ready)
        : chain_(chain), device_(std::move(device)), ready_(ready), stop_(CreateEventW(nullptr, TRUE, FALSE, nullptr)) {
        thread_ = CreateThread(nullptr, 0, [](void* self) -> DWORD { return static_cast<Pictures*>(self)->Run(), 0; }, this, 0, nullptr);
        if (thread_ == nullptr) WdfObjectDelete(chain_);
    }
    ~Pictures() {
        SetEvent(stop_);
        if (thread_ != nullptr) {
            WaitForSingleObject(thread_, INFINITE);
            CloseHandle(thread_);
        }
        CloseHandle(stop_);
    }
    Pictures(const Pictures&) = delete;
    Pictures& operator=(const Pictures&) = delete;

private:
    void Run() {
        DWORD task = 0;
        const HANDLE priority = AvSetMmThreadCharacteristicsW(L"Distribution", &task);
        Take();
        // Windows hands over a new swap chain once this one is deleted.
        WdfObjectDelete(chain_);
        if (priority != nullptr) AvRevertMmThreadCharacteristics(priority);
    }

    void Take() {
        ComPtr<IDXGIDevice> dxgi;
        if (FAILED(device_.As(&dxgi))) return;
        IDARG_IN_SWAPCHAINSETDEVICE set{};
        set.pDevice = dxgi.Get();
        if (FAILED(IddCxSwapChainSetDevice(chain_, &set))) return;
        const HANDLE either[] = {stop_, ready_};
        while (WaitForSingleObject(stop_, 0) == WAIT_TIMEOUT) {
            IDARG_OUT_RELEASEANDACQUIREBUFFER taken{};
            const HRESULT result = IddCxSwapChainReleaseAndAcquireBuffer(chain_, &taken);
            if (result == E_PENDING) {
                if (WaitForMultipleObjects(2, either, FALSE, 100) == WAIT_FAILED) return;
                continue;
            }
            if (FAILED(result)) return;
            ComPtr<IDXGIResource> picture;
            picture.Attach(taken.MetaData.pSurface);
            picture.Reset();
            if (FAILED(IddCxSwapChainFinishedProcessingFrame(chain_))) return;
        }
    }

    IDDCX_SWAPCHAIN chain_;
    ComPtr<ID3D11Device> device_;
    HANDLE ready_, stop_, thread_ = nullptr;
};

ComPtr<ID3D11Device> DeviceOn(LUID card) {
    ComPtr<IDXGIFactory4> factory;
    ComPtr<IDXGIAdapter1> adapter;
    ComPtr<ID3D11Device> device;
    if (FAILED(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory))) || FAILED(factory->EnumAdapterByLuid(card, IID_PPV_ARGS(&adapter)))) return {};
    D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, nullptr);
    return device;
}

struct Device {
    IDDCX_ADAPTER adapter;
};
struct Monitor {
    Pictures* pictures;
    HANDLE pointer;
};
WDF_DECLARE_CONTEXT_TYPE(Device);
WDF_DECLARE_CONTEXT_TYPE(Monitor);

void LetGo(WDFOBJECT monitor) {
    delete std::exchange(WdfObjectGet_Monitor(monitor)->pictures, nullptr);
}

void OnMonitorGone(WDFOBJECT monitor) {
    LetGo(monitor);
    if (const HANDLE pointer = std::exchange(WdfObjectGet_Monitor(monitor)->pointer, nullptr)) CloseHandle(pointer);
}

/** Keeps the mouse pointer out of the pictures: the device they are shown on draws its own, which never lags. */
void TakePointer(IDDCX_MONITOR monitor) {
    HANDLE& moved = WdfObjectGet_Monitor(monitor)->pointer;
    if (moved == nullptr) moved = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (moved == nullptr) return;
    IDARG_IN_SETUP_HWCURSOR in{};
    in.CursorInfo.Size = sizeof(in.CursorInfo);
    in.CursorInfo.AlphaCursorSupport = TRUE;
    in.CursorInfo.ColorXorCursorSupport = IDDCX_XOR_CURSOR_SUPPORT_FULL;
    in.CursorInfo.MaxX = in.CursorInfo.MaxY = 256;
    in.hNewCursorDataAvailable = moved;
    IddCxMonitorSetupHardwareCursor(monitor, &in);
}

NTSTATUS OnReady(IDDCX_ADAPTER adapter, const IDARG_IN_ADAPTER_INIT_FINISHED* in) {
    if (!NT_SUCCESS(in->AdapterInitStatus)) return in->AdapterInitStatus;
    if (const LUID card = WantedCard(); card.LowPart != 0 || card.HighPart != 0) {
        const IDARG_IN_ADAPTERSETRENDERADAPTER set{card};
        IddCxAdapterSetRenderAdapter(adapter, &set);
    }

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, Monitor);
    attributes.EvtCleanupCallback = OnMonitorGone;
    IDDCX_MONITOR_INFO info{};
    info.Size = sizeof(info);
    info.MonitorType = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    info.MonitorDescription.Size = sizeof(info.MonitorDescription);
    info.MonitorDescription.Type = IDDCX_MONITOR_DESCRIPTION_TYPE_EDID;
    info.MonitorDescription.DataSize = static_cast<UINT>(kEdid.size());
    info.MonitorDescription.pData = const_cast<BYTE*>(kEdid.data());
    // Always the same, so that Windows knows the display again and keeps its scale and place.
    info.MonitorContainerId = {0x6b0f5d5e, 0x5c1f, 0x4c0e, {0x9b, 0x57, 0x3e, 0x1d, 0x0a, 0x52, 0x7c, 0x11}};
    IDARG_IN_MONITORCREATE create{};
    create.ObjectAttributes = &attributes;
    create.pMonitorInfo = &info;
    IDARG_OUT_MONITORCREATE created{};
    if (const NTSTATUS status = IddCxMonitorCreate(adapter, &create, &created); !NT_SUCCESS(status)) return status;
    IDARG_OUT_MONITORARRIVAL arrived{};
    return IddCxMonitorArrival(created.MonitorObject, &arrived);
}

NTSTATUS OnCommit(IDDCX_ADAPTER, const IDARG_IN_COMMITMODES*) {
    return STATUS_SUCCESS;
}

NTSTATUS OnDescription(const IDARG_IN_PARSEMONITORDESCRIPTION* in, IDARG_OUT_PARSEMONITORDESCRIPTION* out) {
    const std::vector<Mode> modes = Modes();
    out->MonitorModeBufferOutputCount = static_cast<UINT>(modes.size());
    out->PreferredMonitorModeIdx = 0;
    if (in->MonitorModeBufferInputCount == 0) return STATUS_SUCCESS;
    if (in->MonitorModeBufferInputCount < modes.size()) return STATUS_BUFFER_TOO_SMALL;
    for (size_t at = 0; at < modes.size(); ++at) {
        IDDCX_MONITOR_MODE mode{};
        mode.Size = sizeof(mode);
        mode.Origin = IDDCX_MONITOR_MODE_ORIGIN_MONITORDESCRIPTOR;
        mode.MonitorVideoSignalInfo = Signal(modes[at], 0);
        in->pMonitorModes[at] = mode;
    }
    return STATUS_SUCCESS;
}

// Only asked of a display without an EDID.
NTSTATUS OnDefaultModes(IDDCX_MONITOR, const IDARG_IN_GETDEFAULTDESCRIPTIONMODES*, IDARG_OUT_GETDEFAULTDESCRIPTIONMODES*) {
    return STATUS_NOT_IMPLEMENTED;
}

NTSTATUS OnTargetModes(IDDCX_MONITOR, const IDARG_IN_QUERYTARGETMODES* in, IDARG_OUT_QUERYTARGETMODES* out) {
    const std::vector<Mode> modes = Modes();
    out->TargetModeBufferOutputCount = static_cast<UINT>(modes.size());
    if (in->TargetModeBufferInputCount < modes.size()) return STATUS_SUCCESS;
    for (size_t at = 0; at < modes.size(); ++at) {
        IDDCX_TARGET_MODE mode{};
        mode.Size = sizeof(mode);
        mode.TargetVideoSignalInfo.targetVideoSignalInfo = Signal(modes[at], 1);
        in->pTargetModes[at] = mode;
    }
    return STATUS_SUCCESS;
}

NTSTATUS OnSwapChain(IDDCX_MONITOR monitor, const IDARG_IN_SETSWAPCHAIN* in) {
    LetGo(monitor);
    if (ComPtr<ID3D11Device> device = DeviceOn(in->RenderAdapterLuid)) {
        WdfObjectGet_Monitor(monitor)->pictures = new (std::nothrow) Pictures(in->hSwapChain, std::move(device), in->hNextSurfaceAvailable);
        if (WdfObjectGet_Monitor(monitor)->pictures != nullptr) {
            TakePointer(monitor);
            return STATUS_SUCCESS;
        }
    }
    // Windows then tries again with a new one.
    WdfObjectDelete(in->hSwapChain);
    return STATUS_SUCCESS;
}

NTSTATUS OnSwapChainGone(IDDCX_MONITOR monitor) {
    LetGo(monitor);
    return STATUS_SUCCESS;
}

NTSTATUS OnPower(WDFDEVICE device, WDF_POWER_DEVICE_STATE) {
    Device* own = WdfObjectGet_Device(device);
    // The display lives through sleep.
    if (own->adapter != nullptr) return STATUS_SUCCESS;
    IDDCX_ENDPOINT_VERSION version{};
    version.Size = sizeof(version);
    version.MajorVer = 1;
    IDDCX_ADAPTER_CAPS caps{};
    caps.Size = sizeof(caps);
    caps.MaxMonitorsSupported = 1;
    caps.EndPointDiagnostics.Size = sizeof(caps.EndPointDiagnostics);
    caps.EndPointDiagnostics.GammaSupport = IDDCX_FEATURE_IMPLEMENTATION_NONE;
    caps.EndPointDiagnostics.TransmissionType = IDDCX_TRANSMISSION_TYPE_WIRED_OTHER;
    caps.EndPointDiagnostics.pEndPointFriendlyName = L"Feresa screen";
    caps.EndPointDiagnostics.pEndPointManufacturerName = L"Feresa";
    caps.EndPointDiagnostics.pEndPointModelName = L"Feresa screen";
    caps.EndPointDiagnostics.pFirmwareVersion = &version;
    caps.EndPointDiagnostics.pHardwareVersion = &version;
    IDARG_IN_ADAPTER_INIT in{};
    in.WdfDevice = device;
    in.pCaps = &caps;
    in.ObjectAttributes = WDF_NO_OBJECT_ATTRIBUTES;
    IDARG_OUT_ADAPTER_INIT out{};
    const NTSTATUS status = IddCxAdapterInitAsync(&in, &out);
    if (NT_SUCCESS(status)) own->adapter = out.AdapterObject;
    return status;
}

NTSTATUS OnDevice(WDFDRIVER, PWDFDEVICE_INIT init) {
    WDF_PNPPOWER_EVENT_CALLBACKS power;
    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&power);
    power.EvtDeviceD0Entry = OnPower;
    WdfDeviceInitSetPnpPowerEventCallbacks(init, &power);

    IDD_CX_CLIENT_CONFIG config;
    IDD_CX_CLIENT_CONFIG_INIT(&config);
    config.EvtIddCxAdapterInitFinished = OnReady;
    config.EvtIddCxAdapterCommitModes = OnCommit;
    config.EvtIddCxParseMonitorDescription = OnDescription;
    config.EvtIddCxMonitorGetDefaultDescriptionModes = OnDefaultModes;
    config.EvtIddCxMonitorQueryTargetModes = OnTargetModes;
    config.EvtIddCxMonitorAssignSwapChain = OnSwapChain;
    config.EvtIddCxMonitorUnassignSwapChain = OnSwapChainGone;
    if (const NTSTATUS status = IddCxDeviceInitConfig(init, &config); !NT_SUCCESS(status)) return status;

    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, Device);
    WDFDEVICE device = nullptr;
    if (const NTSTATUS status = WdfDeviceCreate(&init, &attributes, &device); !NT_SUCCESS(status)) return status;
    return IddCxDeviceInitialize(device);
}

}  // namespace

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT driver, PUNICODE_STRING path) {
    WDF_DRIVER_CONFIG config;
    WDF_DRIVER_CONFIG_INIT(&config, OnDevice);
    return WdfDriverCreate(driver, path, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}
