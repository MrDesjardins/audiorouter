// Control for the verifier-02 bugcheck (2026-12-21, 0xA in nt!KiIpiInterrupt while a new
// m03-bridge-fuzz thread was probing its user stack in PspInitializeThunkContext).
// The fuzzer's heartbeat/CLOSE race creates and joins a std::thread per iteration. This tool
// does only that thread churn: it never opens any device, so AudioRouter's driver plays no
// part. A bugcheck with the same signature here points at the VM, not at the driver.
//
// --ipi-workers adds driver-free cross-processor IPI load (see ipi()), standing in for the
// TLB shootdowns the fuzzer's accepted OPEN/CLOSE pairs cause through the driver.
//
// Usage: thread-churn.exe [--seconds 14400] [--workers 4] [--ipi-workers 0] [--log C:\ar\churn.log]
#include <windows.h>

#include <atomic>
#include <chrono>
#include <cstdio>
#include <cwchar>
#include <string>
#include <thread>
#include <vector>

namespace {

std::atomic<unsigned long long> g_created{0};
std::atomic<bool> g_stop{false};

void churn() {
    while (!g_stop.load(std::memory_order_relaxed)) {
        // Like fuzzer case 5: a fresh thread that makes one system call, then is joined.
        std::thread racer([] {
            volatile char page[64];
            page[0] = 1;
            (void)page[0];
            SwitchToThread();
        });
        racer.join();
        g_created.fetch_add(1, std::memory_order_relaxed);
    }
}

// IPI arm. The fuzzer's accepted OPEN/CLOSE pairs map, pin, unpin and unmap a section in
// system space, so every CLOSE sends TLB-shootdown IPIs to the other processors. This worker
// sends cross-processor IPIs the same kinds of ways without any driver: it unmaps a touched
// pagefile-backed view (a TLB shootdown on processors running this process's threads), and
// calls FlushProcessWriteBuffers (an IPI to every processor running this process).
std::atomic<unsigned long long> g_ipiRounds{0};

void ipi() {
    HANDLE section = CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE, 0, 64 * 1024, nullptr);
    if (!section) return;
    while (!g_stop.load(std::memory_order_relaxed)) {
        void* view = MapViewOfFile(section, FILE_MAP_ALL_ACCESS, 0, 0, 64 * 1024);
        if (view) {
            volatile char* bytes = static_cast<volatile char*>(view);
            for (int offset = 0; offset < 64 * 1024; offset += 4096) bytes[offset] = 1;
            UnmapViewOfFile(view);
        }
        FlushProcessWriteBuffers();
        g_ipiRounds.fetch_add(1, std::memory_order_relaxed);
    }
    CloseHandle(section);
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    unsigned long long seconds = 14400;
    unsigned workers = 4;
    unsigned ipiWorkers = 0;
    std::wstring logPath = L"C:\\ar\\churn.log";
    const wchar_t* usage = L"Usage: thread-churn.exe [--seconds N] [--workers 1..16] [--ipi-workers 0..16] [--log path]\n";
    for (int i = 1; i + 1 < argc; i += 2) {
        if (!wcscmp(argv[i], L"--seconds")) seconds = _wcstoui64(argv[i + 1], nullptr, 10);
        else if (!wcscmp(argv[i], L"--workers")) workers = static_cast<unsigned>(_wcstoui64(argv[i + 1], nullptr, 10));
        else if (!wcscmp(argv[i], L"--ipi-workers")) ipiWorkers = static_cast<unsigned>(_wcstoui64(argv[i + 1], nullptr, 10));
        else if (!wcscmp(argv[i], L"--log")) logPath = argv[i + 1];
        else {
            std::fwprintf(stderr, usage);
            return 2;
        }
    }
    if ((argc % 2) == 0 || workers == 0 || workers > 16 || ipiWorkers > 16 || seconds == 0 || seconds > 7 * 86400) {
        std::fwprintf(stderr, usage);
        return 2;
    }
    const auto start = std::chrono::steady_clock::now();
    std::vector<std::thread> pool;
    for (unsigned i = 0; i < workers; ++i) pool.emplace_back(churn);
    for (unsigned i = 0; i < ipiWorkers; ++i) pool.emplace_back(ipi);
    for (;;) {
        std::this_thread::sleep_for(std::chrono::seconds(10));
        const auto elapsed = std::chrono::duration_cast<std::chrono::seconds>(std::chrono::steady_clock::now() - start).count();
        SYSTEMTIME now;
        GetLocalTime(&now);
        FILE* log = nullptr;
        if (_wfopen_s(&log, logPath.c_str(), L"a") == 0 && log) {
            std::fwprintf(log, L"%04u-%02u-%02uT%02u:%02u:%02u elapsed=%lld threads=%llu ipi=%llu tick=%llu\n", now.wYear,
                          now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, static_cast<long long>(elapsed),
                          g_created.load(), g_ipiRounds.load(), GetTickCount64());
            std::fclose(log);
        }
        if (static_cast<unsigned long long>(elapsed) >= seconds) break;
    }
    g_stop = true;
    for (auto& t : pool) t.join();
    std::wprintf(L"thread-churn done: %llu threads, %llu IPI rounds in %llu s\n", g_created.load(), g_ipiRounds.load(), seconds);
    return 0;
}
