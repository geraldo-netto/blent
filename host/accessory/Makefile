CC ?= cc
CFLAGS ?= -O2 -g
LIBUSB_CFLAGS ?= $(shell pkg-config --cflags libusb-1.0)
LIBUSB_LIBS ?= -l:libusb-1.0.so.0

OUTPUT ?= blent-usb-io

SOURCES = stream.c accessory.c contract.c discovery.c availability.c
INCLUDES = $(LIBUSB_CFLAGS)
THREAD_FLAGS = -pthread
LIBRARIES = -pthread $(LIBUSB_LIBS)
include ../native.mk
