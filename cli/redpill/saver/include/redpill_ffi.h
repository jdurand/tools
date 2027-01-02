#ifndef REDPILL_FFI_H
#define REDPILL_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct RedpillEngine RedpillEngine;

typedef struct RedpillCell {
    uint32_t codepoint;
    uint8_t r;
    uint8_t g;
    uint8_t b;
    uint8_t flags;
    uint8_t _pad;
} RedpillCell;

typedef struct RedpillConfig {
    uint8_t color;
    uint8_t speed;
    uint8_t dense;
    uint8_t tail_fade;
    uint8_t depth;
    uint8_t fractional;
    uint8_t flash;
    uint8_t bg_r;
    uint8_t bg_g;
    uint8_t bg_b;
} RedpillConfig;

enum {
    REDPILL_CELL_BOLD = 1 << 0,
    REDPILL_CELL_DIM = 1 << 1,
    REDPILL_CELL_CONTINUATION = 1 << 2,
};

enum {
    REDPILL_COLOR_GREEN = 0,
    REDPILL_COLOR_CYAN = 1,
    REDPILL_COLOR_MAGENTA = 2,
    REDPILL_COLOR_BLUE = 3,
    REDPILL_COLOR_RED = 4,
    REDPILL_COLOR_YELLOW = 5,
    REDPILL_COLOR_WHITE = 6,
    REDPILL_COLOR_RAINBOW = 7,
};

const char *redpill_engine_version(void);
RedpillEngine *redpill_engine_new(uint16_t cols, uint16_t rows, RedpillConfig cfg, const char *message_utf8);
void redpill_engine_free(RedpillEngine *engine);
void redpill_engine_configure(RedpillEngine *engine, RedpillConfig cfg, const char *message_utf8);
void redpill_engine_resize(RedpillEngine *engine, uint16_t cols, uint16_t rows);
void redpill_engine_step(RedpillEngine *engine);
const RedpillCell *redpill_engine_cells(const RedpillEngine *engine, size_t *out_len);
uint32_t redpill_engine_frame_interval_ms(const RedpillEngine *engine);

#ifdef __cplusplus
}
#endif

#endif
