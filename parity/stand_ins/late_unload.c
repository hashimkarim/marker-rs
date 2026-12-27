// Preloaded by parity/exits.sh, to make a rare race certain: a thread that
// unloads PDFium waits until the process has begun to exit, and PDFium's exit
// handlers take a while to start. If nothing keeps the two apart, the handler
// is called after its code has gone.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static atomic_int exiting;
static void begin(void) { atomic_store(&exiting, 1); }
static int is_main(void) { return syscall(SYS_gettid) == getpid(); }

int dlclose(void *library) {
    static int (*real)(void *);
    if (!real) real = (int (*)(void *))dlsym(RTLD_NEXT, "dlclose");
    if (!is_main()) {
        atexit(begin);  // the last one registered is the first one called
        for (int i = 0; i < 2000 && !atomic_load(&exiting); i++) usleep(100);
    }
    return real(library);
}

struct handler { void (*run)(void *); void *data; };
static void late(void *data) {
    struct handler *h = data;
    if (atomic_load(&exiting) && is_main()) usleep(20000);
    h->run(h->data);
}

int __cxa_atexit(void (*run)(void *), void *data, void *library) {
    static int (*real)(void (*)(void *), void *, void *);
    if (!real) real = (int (*)(void (*)(void *), void *, void *))dlsym(RTLD_NEXT, "__cxa_atexit");
    Dl_info info;
    if (library && dladdr(library, &info) && info.dli_fname && strstr(info.dli_fname, "pdfium")) {
        struct handler *h = malloc(sizeof *h);
        h->run = run, h->data = data;
        return real(late, h, library);
    }
    return real(run, data, library);
}
