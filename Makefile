DEV_ID := app.fadogen.app.dev

UNAME := $(shell uname -s)
ifeq ($(UNAME),Darwin)
  DEV_DIR := $(HOME)/Library/Application Support/$(DEV_ID)
else
  DEV_DIR := $(HOME)/.local/share/$(DEV_ID)
endif

.PHONY: reset

reset:
	rm -rf "$(DEV_DIR)/"
	@echo "Application data deleted (dev)"
