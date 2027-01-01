/* The WASI layer is single-threaded: `spawn` is rejected with E0603.
 * This header exists only so includes of <pthread.h> do not fail. */
#ifndef AIL_WASI_PTHREAD_H
#define AIL_WASI_PTHREAD_H
#endif
