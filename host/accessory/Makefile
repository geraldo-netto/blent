CC ?= cc
CFLAGS ?= -O2 -g
LIBUSB_CFLAGS ?= $(shell pkg-config --cflags libusb-1.0)
LIBUSB_LIBS ?= -l:libusb-1.0.so.0

OUTPUT ?= blent-usb-io

# Make targets split on spaces. Keep the output path as literal recipe data.
quote = '$(subst ','"'"',$(1))'
.PHONY: all
all: stream.c accessory.c contract.c discovery.c availability.c accessory.h
	mkdir -p "$$(dirname -- $(call quote,$(value OUTPUT)))"
	$(CC) -std=c11 $(CFLAGS) -Wall -Wextra -Werror $(LIBUSB_CFLAGS) stream.c accessory.c contract.c discovery.c availability.c -pthread $(LIBUSB_LIBS) -o $(call quote,$(value OUTPUT))

.PHONY: clean
clean:
	rm -f -- $(call quote,$(value OUTPUT))
