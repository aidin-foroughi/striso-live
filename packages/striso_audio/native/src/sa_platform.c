/* The operating-system bits of striso_audio: see sa_platform.h. */
#include "sa_platform.h"

#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <shlobj.h>

typedef struct {
    void (*fn)(void*);
    void* arg;
} tramp;

static DWORD WINAPI thread_main(LPVOID p) {
    tramp t = *(tramp*)p;
    free(p);
    t.fn(t.arg);
    return 0;
}

sa_thread sa_thread_start(void (*fn)(void*), void* arg) {
    tramp* t = (tramp*)malloc(sizeof(tramp));
    if (!t) return NULL;
    t->fn = fn;
    t->arg = arg;
    HANDLE h = CreateThread(NULL, 0, thread_main, t, 0, NULL);
    if (!h) free(t);
    return (sa_thread)h;
}

void sa_thread_join(sa_thread t) {
    if (!t) return;
    WaitForSingleObject((HANDLE)t, INFINITE);
    CloseHandle((HANDLE)t);
}

static wchar_t* widen(const char* s) {
    int n = MultiByteToWideChar(CP_UTF8, 0, s, -1, NULL, 0);
    if (n <= 0) return NULL;
    wchar_t* w = (wchar_t*)malloc(sizeof(wchar_t) * (size_t)n);
    if (w && MultiByteToWideChar(CP_UTF8, 0, s, -1, w, n) <= 0) {
        free(w);
        return NULL;
    }
    return w;
}

FILE* sa_fopen_utf8(const char* path, const char* mode) {
    wchar_t *wp = widen(path), *wm = widen(mode);
    FILE* f = NULL;
    if (wp && wm) f = _wfopen(wp, wm);
    free(wp);
    free(wm);
    return f;
}

int sa_documents_dir_impl(char* out, int size) {
    /* FOLDERID_Documents {FDD39AD0-238F-46AF-ADB4-6C85480369C7} */
    static const GUID documents = {0xFDD39AD0, 0x238F, 0x46AF, {0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7}};
    PWSTR w = NULL;
    int n = 0;
    if (SUCCEEDED(SHGetKnownFolderPath(&documents, 0, NULL, &w)) && w) {
        n = WideCharToMultiByte(CP_UTF8, 0, w, -1, out, size, NULL, NULL);
        n = n > 0 ? n - 1 : 0;
    }
    if (w) CoTaskMemFree(w);
    if (n == 0 && size > 0) out[0] = 0;
    return n;
}

#else
#include <pthread.h>

typedef struct {
    void (*fn)(void*);
    void* arg;
} tramp;

static void* thread_main(void* p) {
    tramp t = *(tramp*)p;
    free(p);
    t.fn(t.arg);
    return NULL;
}

sa_thread sa_thread_start(void (*fn)(void*), void* arg) {
    pthread_t* th = (pthread_t*)malloc(sizeof(pthread_t));
    tramp* t = (tramp*)malloc(sizeof(tramp));
    if (!th || !t) {
        free(th);
        free(t);
        return NULL;
    }
    t->fn = fn;
    t->arg = arg;
    if (pthread_create(th, NULL, thread_main, t) != 0) {
        free(th);
        free(t);
        return NULL;
    }
    return (sa_thread)th;
}

void sa_thread_join(sa_thread t) {
    if (!t) return;
    pthread_join(*(pthread_t*)t, NULL);
    free(t);
}

FILE* sa_fopen_utf8(const char* path, const char* mode) { return fopen(path, mode); }

int sa_documents_dir_impl(char* out, int size) {
    const char* home = getenv("HOME");
    if (!home || size <= 0) return 0;
    int n = snprintf(out, (size_t)size, "%s/Documents", home);
    if (n < 0 || n >= size) {
        out[0] = 0;
        return 0;
    }
    return n;
}
#endif
