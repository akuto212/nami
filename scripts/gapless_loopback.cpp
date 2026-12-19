// Diagnostic only. Receive the test player's WASAPI mix, never an input device.
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <wrl.h>
#include <io.h>
#include <fcntl.h>
#include <cstdio>
#include <vector>

using namespace Microsoft::WRL;

struct Activation final : RuntimeClass<RuntimeClassFlags<ClassicCom>,
                                       IActivateAudioInterfaceCompletionHandler, FtmBase> {
    HANDLE done = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    HRESULT result = E_FAIL;
    ComPtr<IAudioClient> client;

    ~Activation() { CloseHandle(done); }
    STDMETHODIMP ActivateCompleted(IActivateAudioInterfaceAsyncOperation* op) override {
        ComPtr<IUnknown> object;
        HRESULT status = E_FAIL;
        result = op->GetActivateResult(&status, &object);
        if (SUCCEEDED(result)) result = status;
        if (SUCCEEDED(result)) result = object.As(&client);
        SetEvent(done);
        return S_OK;
    }
};

#define CHECK(call) do { HRESULT hr_ = (call); if (FAILED(hr_)) { \
    fprintf(stderr, "line %d HRESULT %08lx\n", __LINE__, hr_); return 1; } } while (0)

int main(int argc, char** argv) {
    if (argc != 2 || _isatty(_fileno(stdout))) return 1;
    DWORD pid = strtoul(argv[1], nullptr, 10);
    HANDLE player = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, pid);
    wchar_t path[32768];
    DWORD size = ARRAYSIZE(path);
    if (!player || !QueryFullProcessImageNameW(player, 0, path, &size) ||
        !wcsrchr(path, L'\\') || _wcsicmp(wcsrchr(path, L'\\'), L"\\audio-spike.exe")) return 1;
    CHECK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    AUDIOCLIENT_ACTIVATION_PARAMS params{};
    params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
    params.ProcessLoopbackParams.TargetProcessId = pid;
    params.ProcessLoopbackParams.ProcessLoopbackMode = PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE;
    PROPVARIANT arg{};
    arg.vt = VT_BLOB;
    arg.blob = {sizeof(params), reinterpret_cast<BYTE*>(&params)};
    auto activation = Make<Activation>();
    ComPtr<IActivateAudioInterfaceAsyncOperation> op;
    CHECK(ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, __uuidof(IAudioClient),
                                     &arg, activation.Get(), &op));
    if (WaitForSingleObject(activation->done, 5000) != WAIT_OBJECT_0) return 1;
    CHECK(activation->result);
    auto client = activation->client;
    WAVEFORMATEX format{WAVE_FORMAT_IEEE_FLOAT, 2, 48000, 384000, 8, 32, 0};
    CHECK(client->Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
                             2000000, 0, &format, nullptr));
    ComPtr<IAudioCaptureClient> input;
    CHECK(client->GetService(IID_PPV_ARGS(&input)));
    std::vector<float> data;
    data.reserve(2 * 48000 * 34);
    CHECK(client->Start());
    fprintf(stderr, "ready\n");
    const auto deadline = GetTickCount64() + 33000;
    while (GetTickCount64() < deadline && WaitForSingleObject(player, 3) == WAIT_TIMEOUT) {
        UINT32 frames;
        CHECK(input->GetNextPacketSize(&frames));
        if (!frames) continue;
        BYTE* packet;
        DWORD flags;
        CHECK(input->GetBuffer(&packet, &frames, &flags, nullptr, nullptr));
        if ((!data.empty() && (flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY)) ||
            data.size() + frames * 2 > data.capacity()) {
            fprintf(stderr, "discontinuity at %zu\n", data.size()/2);
            return 1;
        }
        auto offset = data.size();
        data.resize(offset + 2 * frames);
        if (!(flags & AUDCLNT_BUFFERFLAGS_SILENT)) memcpy(data.data()+offset, packet, 8 * frames);
        CHECK(input->ReleaseBuffer(frames));
    }
    CHECK(client->Stop());
    CloseHandle(player);
    _setmode(_fileno(stdout), _O_BINARY);
    return fwrite(data.data(), sizeof(float), data.size(), stdout) == data.size() ? 0 : 1;
}
