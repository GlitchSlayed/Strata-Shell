// Profiling-only pthread interposer. Charge a sample to the thread whose CPU
// clock expired, including threads created inside Mesa and other native libraries.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <signal.h>

extern int ProfilingIsEnabledForAllThreads(void);
extern void ProfilerRegisterThread(void);

typedef void *(*entry_point)(void *);
struct thread_start {
    entry_point entry;
    void *arg;
};

static void *profiled_entry(void *context) {
    struct thread_start start = *(struct thread_start *)context;
    free(context);
    // Driver workers can inherit a blocked signal set. Reserve SIGPROF for
    // this profiling run so their CPU timers can actually deliver samples.
    sigset_t signals;
    sigemptyset(&signals);
    sigaddset(&signals, SIGPROF);
    pthread_sigmask(SIG_UNBLOCK, &signals, NULL);
    ProfilerRegisterThread();
    return start.entry(start.arg);
}

int pthread_create(pthread_t *thread, const pthread_attr_t *attr,
                   entry_point entry, void *arg) {
    int (*create)(pthread_t *, const pthread_attr_t *, entry_point, void *) =
        dlsym(RTLD_NEXT, "pthread_create");
    if (!create) return EAGAIN;
    // In a signal-triggered capture, workers often start before the first sample.
    // Register their timers at thread entry so the next interval includes them.
    if (!ProfilingIsEnabledForAllThreads() &&
        !(getenv("CPUPROFILE") && getenv("CPUPROFILESIGNAL")))
        return create(thread, attr, entry, arg);
    struct thread_start *start = malloc(sizeof *start);
    if (!start) return ENOMEM;
    *start = (struct thread_start){entry, arg};
    int result = create(thread, attr, profiled_entry, start);
    if (result) free(start);
    return result;
}
