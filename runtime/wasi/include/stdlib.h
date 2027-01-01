/* Freestanding <stdlib.h> for the AIL WASI layer: bump allocator over
 * wasm linear memory (free is a no-op; see ail_wasi.c) plus exit/abort
 * via proc_exit/trap. Only implemented symbols are declared. */
#ifndef AIL_WASI_STDLIB_H
#define AIL_WASI_STDLIB_H
#include <stddef.h>
void* malloc(size_t size);
void* calloc(size_t nmemb, size_t size);
void* realloc(void* ptr, size_t size);
void free(void* ptr);
void exit(int status);
void abort(void);
long long llabs(long long j);
long labs(long j);
int abs(int j);
int atoi(const char* nptr);
void qsort(void* base, size_t nmemb, size_t size,
           int (*compar)(const void*, const void*));
void* bsearch(const void* key, const void* base, size_t nmemb, size_t size,
              int (*compar)(const void*, const void*));
#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1
#endif
