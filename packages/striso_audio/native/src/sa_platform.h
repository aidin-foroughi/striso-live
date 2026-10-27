/* The few operating-system bits striso_audio keeps beside native-io (which has the devices, the
 * clock and the real-time scheduling): its control thread, UTF-8 file names, the Documents folder. */
#ifndef SA_PLATFORM_H
#define SA_PLATFORM_H

#include <stdint.h>
#include <stdio.h>

typedef void* sa_thread;
sa_thread sa_thread_start(void (*fn)(void*), void* arg); /* NULL on failure */
void sa_thread_join(sa_thread t);

FILE* sa_fopen_utf8(const char* path, const char* mode);
int sa_documents_dir_impl(char* out, int size);

#endif
