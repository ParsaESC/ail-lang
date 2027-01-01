/* Freestanding <stdio.h> for the AIL WASI layer: only the symbols
 * runtime/wasi/ail_wasi.c implements (over fd_write). Emitted AIL C11
 * includes this header unconditionally; printf-family formatting is
 * done by ail_fmt_* + ail_print*_str, not libc. */
#ifndef AIL_WASI_STDIO_H
#define AIL_WASI_STDIO_H
#include <stddef.h>
typedef struct AilWasiFile FILE;
extern FILE* const stdout;
extern FILE* const stderr;
int puts(const char* s);
int fputs(const char* s, FILE* stream);
int putchar(int c);
int fflush(FILE* stream);
#endif
