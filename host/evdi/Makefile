CC = gcc
CFLAGS ?= -O3
OUTPUT ?= evdi_helper
EVDI_LIBRARY_DIR ?=

# One production source list and strict language/warning policy for every package.
SOURCES = evdi_helper.c device.c edid.c options.c conversion.c frame_exchange.c fifo_writer.c capture.c \
          capture_activity.c capture_cadence.c capture_control.c capture_stats.c \
          cursor_overlay.c raw_ring.c \
          writer.c idle_control.c

INCLUDES = -I.
library_path = $(if $(value EVDI_LIBRARY_DIR),-L$(call quote,$(value EVDI_LIBRARY_DIR)))
LIBRARIES = $(library_path) -levdi -lpthread -Wl,-rpath,'$$ORIGIN'
include ../native.mk
