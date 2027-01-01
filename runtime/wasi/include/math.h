/* Freestanding <math.h> for the AIL WASI layer: sqrt/fabs/floor/ceil
 * are single wasm instructions. Transcendental functions (sin, exp,
 * log, pow, tanh, ...) have no libm here and are rejected at compile
 * time with E0603 instead of being stubbed. */
#ifndef AIL_WASI_MATH_H
#define AIL_WASI_MATH_H
double sqrt(double x);
double fabs(double x);
double floor(double x);
double ceil(double x);
#endif
