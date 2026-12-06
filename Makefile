# Builds and installs LightTracker's command-line tool, desktop player and C library from a source tree.
#
#   make                                   build all three (Rust 1.97.0, pkg-config, GTK 4.10+ and ALSA headers)
#   make install PREFIX=/usr DESTDIR=/tmp/stage   copy what make built; it builds nothing, so it runs as root safely
#   make uninstall PREFIX=/usr DESTDIR=/tmp/stage
#   make dist                              the source and vendored-crates tarballs of this version
#
# Every directory below can be set on the command line; DESTDIR stages an install for a package.

PREFIX ?= /usr/local
EXEC_PREFIX ?= $(PREFIX)
BINDIR ?= $(EXEC_PREFIX)/bin
LIBDIR ?= $(EXEC_PREFIX)/lib
INCLUDEDIR ?= $(PREFIX)/include
DATAROOTDIR ?= $(PREFIX)/share
DATADIR ?= $(DATAROOTDIR)
MANDIR ?= $(DATAROOTDIR)/man
PKGCONFIGDIR ?= $(LIBDIR)/pkgconfig
BASHCOMPLETIONDIR ?= $(DATAROOTDIR)/bash-completion/completions
ZSHCOMPLETIONDIR ?= $(DATAROOTDIR)/zsh/site-functions
FISHCOMPLETIONDIR ?= $(DATAROOTDIR)/fish/vendor_completions.d
LICENSEDIR ?= $(DATAROOTDIR)/licenses/lighttracker
DESTDIR ?=
# VORBIS=0 builds the command-line tool and the desktop player without Ogg Vorbis export, for a distribution that
# takes no prebuilt WebAssembly in its sources (crates/lighttracker-encoders/vendor/ogg.wasm).
VORBIS ?= 1

CARGO ?= cargo
CARGO_FLAGS ?= --locked
INSTALL ?= install
INSTALL_PROGRAM ?= $(INSTALL) -m 0755
INSTALL_DATA ?= $(INSTALL) -m 0644

APP_ID := io.github.lehonti.LightTracker
VERSION := $(shell sed -n 's/^version = "\(.*\)"$$/\1/p' Cargo.toml | head -n 1)
# The shared library's SONAME follows the C interface version: a plugin built for one never loads another.
INTERFACE := $(shell sed -n 's/^interface_version=//p' crates/lighttracker-c/abi-pin.txt)
SONAME := liblighttracker_c.so.$(INTERFACE)

FEATURES := $(if $(filter 0,$(VORBIS)),--no-default-features,)
# Where the programs are built (or were staged), and the library's own build: a target directory of its own, so the
# SONAME this build gives it never reaches target/library, which the tree's tests and in-tree link commands load.
PROGRAM_DIR ?= target/program
LIBRARY_TARGET := target/install
LIBRARY_DIR := $(LIBRARY_TARGET)/library

.PHONY: all build cli gtk lib install install-cli install-gtk install-lib install-licenses uninstall dist

all: build
build: cli gtk lib

cli:
	$(CARGO) build $(CARGO_FLAGS) $(FEATURES) --profile program -p lighttracker-cli --bin lighttracker

gtk:
	$(CARGO) build $(CARGO_FLAGS) $(FEATURES) --profile program -p lighttracker-gtk --bin lighttracker-gtk

lib:
	$(CARGO) rustc $(CARGO_FLAGS) --profile library --target-dir $(LIBRARY_TARGET) -p lighttracker-c \
		--crate-type staticlib,cdylib -- -C link-arg=-Wl,-soname,$(SONAME)

install: install-cli install-gtk install-lib install-licenses

# LightTracker is MIT; the programs carry the crates they link, under the licenses data/THIRD-PARTY-LICENSES.txt
# holds (node scripts/third-party.ts), and with Ogg Vorbis export libvorbis and libogg (BSD-3-Clause).
install-licenses:
	$(INSTALL) -d $(DESTDIR)$(LICENSEDIR)
	$(INSTALL_DATA) LICENSE $(DESTDIR)$(LICENSEDIR)/LICENSE
	$(INSTALL_DATA) data/THIRD-PARTY-LICENSES.txt $(DESTDIR)$(LICENSEDIR)/THIRD-PARTY-LICENSES.txt
	$(if $(filter 0,$(VORBIS)),,$(INSTALL_DATA) crates/lighttracker-encoders/vendor/LICENSES.txt \
		$(DESTDIR)$(LICENSEDIR)/LICENSES-ogg-vorbis.txt)

# Each install target copies what is built and stops, naming the target that builds it, when something is missing.
built = @test -e $(1) || { echo "$(1) is not built: run make $(2) first" >&2; exit 1; }
# A manual page, completion or metainfo file as the build words it: with VORBIS=0 the default build's mentions of Ogg
# Vorbis are worded away by data/without-vorbis.sed (the CLI's golden tests hold that to what such a build generates).
install_doc = $(if $(filter 0,$(VORBIS)),sed -f data/without-vorbis.sed $(1) > $(2) && chmod 0644 $(2),$(INSTALL_DATA) $(1) $(2))

install-cli:
	$(call built,$(PROGRAM_DIR)/lighttracker,cli)
	$(INSTALL) -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(MANDIR)/man1 $(DESTDIR)$(BASHCOMPLETIONDIR) \
		$(DESTDIR)$(ZSHCOMPLETIONDIR) $(DESTDIR)$(FISHCOMPLETIONDIR)
	$(INSTALL_PROGRAM) $(PROGRAM_DIR)/lighttracker $(DESTDIR)$(BINDIR)/lighttracker
	$(call install_doc,data/man/lighttracker.1,$(DESTDIR)$(MANDIR)/man1/lighttracker.1)
	$(call install_doc,data/completions/lighttracker.bash,$(DESTDIR)$(BASHCOMPLETIONDIR)/lighttracker)
	$(call install_doc,data/completions/_lighttracker,$(DESTDIR)$(ZSHCOMPLETIONDIR)/_lighttracker)
	$(call install_doc,data/completions/lighttracker.fish,$(DESTDIR)$(FISHCOMPLETIONDIR)/lighttracker.fish)

install-gtk:
	$(call built,$(PROGRAM_DIR)/lighttracker-gtk,gtk)
	$(INSTALL) -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(MANDIR)/man1 $(DESTDIR)$(DATADIR)/applications \
		$(DESTDIR)$(DATADIR)/metainfo $(DESTDIR)$(DATADIR)/mime/packages \
		$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps
	$(INSTALL_PROGRAM) $(PROGRAM_DIR)/lighttracker-gtk $(DESTDIR)$(BINDIR)/lighttracker-gtk
	$(call install_doc,data/man/lighttracker-gtk.1,$(DESTDIR)$(MANDIR)/man1/lighttracker-gtk.1)
	$(INSTALL_DATA) data/$(APP_ID).desktop $(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop
	$(call install_doc,data/$(APP_ID).metainfo.xml,$(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml)
	$(INSTALL_DATA) data/$(APP_ID).xml $(DESTDIR)$(DATADIR)/mime/packages/$(APP_ID).xml
	$(INSTALL_DATA) data/icons/hicolor/scalable/apps/$(APP_ID).svg \
		$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg

install-lib:
	$(call built,$(LIBRARY_DIR)/liblighttracker_c.so,lib)
	$(INSTALL) -d $(DESTDIR)$(LIBDIR) $(DESTDIR)$(INCLUDEDIR) $(DESTDIR)$(PKGCONFIGDIR)
	$(INSTALL_PROGRAM) $(LIBRARY_DIR)/liblighttracker_c.so $(DESTDIR)$(LIBDIR)/$(SONAME)
	ln -sf $(SONAME) $(DESTDIR)$(LIBDIR)/liblighttracker_c.so
	$(INSTALL_DATA) $(LIBRARY_DIR)/liblighttracker_c.a $(DESTDIR)$(LIBDIR)/liblighttracker_c.a
	$(INSTALL_DATA) crates/lighttracker-c/include/lighttracker.h $(DESTDIR)$(INCLUDEDIR)/lighttracker.h
	sed -e 's|@PREFIX@|$(PREFIX)|g' -e 's|@LIBDIR@|$(LIBDIR)|g' -e 's|@INCLUDEDIR@|$(INCLUDEDIR)|g' \
		-e 's|@VERSION@|$(VERSION)|g' crates/lighttracker-c/lighttracker-c.pc.in \
		> $(DESTDIR)$(PKGCONFIGDIR)/lighttracker-c.pc
	chmod 0644 $(DESTDIR)$(PKGCONFIGDIR)/lighttracker-c.pc

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/lighttracker $(DESTDIR)$(BINDIR)/lighttracker-gtk \
		$(DESTDIR)$(MANDIR)/man1/lighttracker.1 $(DESTDIR)$(MANDIR)/man1/lighttracker-gtk.1 \
		$(DESTDIR)$(BASHCOMPLETIONDIR)/lighttracker $(DESTDIR)$(ZSHCOMPLETIONDIR)/_lighttracker \
		$(DESTDIR)$(FISHCOMPLETIONDIR)/lighttracker.fish \
		$(DESTDIR)$(DATADIR)/applications/$(APP_ID).desktop \
		$(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml \
		$(DESTDIR)$(DATADIR)/mime/packages/$(APP_ID).xml \
		$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg \
		$(DESTDIR)$(LIBDIR)/$(SONAME) $(DESTDIR)$(LIBDIR)/liblighttracker_c.so \
		$(DESTDIR)$(LIBDIR)/liblighttracker_c.a $(DESTDIR)$(INCLUDEDIR)/lighttracker.h \
		$(DESTDIR)$(PKGCONFIGDIR)/lighttracker-c.pc \
		$(DESTDIR)$(LICENSEDIR)/LICENSE $(DESTDIR)$(LICENSEDIR)/LICENSES-ogg-vorbis.txt \
		$(DESTDIR)$(LICENSEDIR)/THIRD-PARTY-LICENSES.txt

# The source as git has it at HEAD, and beside it every crate Cargo.lock names with the .cargo/config.toml that
# points Cargo at them: unpacked over the source, the tree builds without a network. Both are the same bytes each
# time for a commit on any machine: git archive's tar and the vendored files in name order, owned by root, dated at
# the commit, with permissions that ignore the umask, each compressed by gzip without a name or a time.
SOURCE_DATE_EPOCH ?= $(shell git log -1 --format=%ct 2>/dev/null)
dist:
	@git diff --quiet HEAD -- Cargo.lock || { echo "Cargo.lock differs from HEAD's: commit it, so both tarballs name the same crates" >&2; exit 1; }
	rm -rf dist-stage
	mkdir -p dist-stage/lighttracker-$(VERSION)/.cargo
	git archive --format=tar --prefix=lighttracker-$(VERSION)/ -o lighttracker-$(VERSION).tar HEAD
	gzip -9nf lighttracker-$(VERSION).tar
	cd dist-stage/lighttracker-$(VERSION) && $(CARGO) vendor --locked --versioned-dirs \
		--manifest-path $(CURDIR)/Cargo.toml vendor > .cargo/config.toml
	tar -C dist-stage --sort=name --mtime=@$(SOURCE_DATE_EPOCH) --owner=0 --group=0 --numeric-owner \
		--mode=u=rwX,go=rX --format=gnu -cf lighttracker-$(VERSION)-vendor.tar lighttracker-$(VERSION)
	gzip -9nf lighttracker-$(VERSION)-vendor.tar
	rm -rf dist-stage
