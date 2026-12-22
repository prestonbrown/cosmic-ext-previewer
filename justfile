name := 'cosmic-ext-previewer'
export APPID := 'io.github.prestonbrown.cosmic-ext-previewer'

rootdir := ''
prefix := '/usr'

base-dir := absolute_path(clean(rootdir / prefix))

cargo-target-dir := env('CARGO_TARGET_DIR', 'target')
bin-src := cargo-target-dir / 'release' / name
bin-dst := base-dir / 'bin' / name

desktop := APPID + '.desktop'
desktop-src := 'res' / desktop
desktop-dst := clean(rootdir / prefix) / 'share' / 'applications' / desktop

lintian-overrides-dst := base-dir / 'share' / 'lintian' / 'overrides' / name
man-src := 'res' / (name + '.1')
man-dst := base-dir / 'share' / 'man' / 'man1' / (name + '.1')

thumbnailer := APPID + '.thumbnailer'
thumbnailer-src := 'res' / thumbnailer
thumbnailer-dst := base-dir / 'share' / 'thumbnailers' / thumbnailer

mime-xml := APPID + '.xml'
mime-xml-src := 'res' / mime-xml
mime-xml-dst := base-dir / 'share' / 'mime' / 'packages' / mime-xml

metainfo := APPID + '.metainfo.xml'
metainfo-src := 'res' / metainfo
metainfo-dst := base-dir / 'share' / 'metainfo' / metainfo

icon-svg := APPID + '.svg'
icon-src := 'res' / icon-svg
icon-dst := base-dir / 'share' / 'icons' / 'hicolor' / 'scalable' / 'apps' / icon-svg

icon-symbolic-svg := APPID + '-symbolic.svg'
icon-symbolic-src := 'res' / icon-symbolic-svg
icon-symbolic-dst := base-dir / 'share' / 'icons' / 'hicolor' / 'symbolic' / 'apps' / icon-symbolic-svg

dbus-service := APPID + '.service'
dbus-service-src := 'res' / dbus-service
dbus-service-dst := base-dir / 'share' / 'dbus-1' / 'services' / dbus-service

# Default recipe which runs `just build-release`
default: build-release

# Runs `cargo clean`
clean:
    cargo clean

# Removes vendored dependencies
clean-vendor:
    rm -rf .cargo .cargo-vendor

# `cargo clean` and removes vendored dependencies
clean-dist: clean clean-vendor

# Compiles with debug profile
build-debug *args:
    cargo build {{args}}

# Compiles with release profile
build-release *args: (build-debug '--release' args)

# Compiles release profile with vendored dependencies
build-vendored *args: vendor (build-release '--frozen --offline' args)

# Runs a clippy check
clippy *args:
    cargo clippy {{args}} -- -D warnings

# Runs tests with the test-fast profile (release optimization, fast rebuilds)
test *args:
    cargo test --profile test-fast {{args}}

# Checks formatting
fmt:
    cargo fmt --check

# Formats code
fmt-fix:
    cargo fmt

# Installs files
install:
    install -Dm0755 {{bin-src}} {{bin-dst}}
    install -Dm0644 {{desktop-src}} {{desktop-dst}}
    install -Dm0644 debian/lintian-overrides {{lintian-overrides-dst}}
    install -Dm0644 {{man-src}} {{man-dst}}
    install -Dm0644 {{dbus-service-src}} {{dbus-service-dst}}
    install -Dm0644 {{thumbnailer-src}} {{thumbnailer-dst}}
    install -Dm0644 {{mime-xml-src}} {{mime-xml-dst}}
    install -Dm0644 {{metainfo-src}} {{metainfo-dst}}
    install -Dm0644 {{icon-src}} {{icon-dst}}
    install -Dm0644 {{icon-symbolic-src}} {{icon-symbolic-dst}}

# Uninstalls installed files
uninstall:
    rm -f {{bin-dst}} {{desktop-dst}} {{lintian-overrides-dst}} {{man-dst}} {{man-dst}}.gz {{dbus-service-dst}} {{thumbnailer-dst}} {{mime-xml-dst}} {{metainfo-dst}} {{icon-dst}} {{icon-symbolic-dst}}

# Vendor dependencies locally
vendor:
    #!/usr/bin/env bash
    set -euxo pipefail
    rm -rf .cargo .cargo-vendor
    mkdir -p .cargo
    cargo vendor --locked .cargo-vendor > .cargo/config.toml

# Builds the .deb via dpkg-buildpackage (runs `just install` through debian/rules)
package:
    #!/usr/bin/env bash
    set -euxo pipefail
    version="$(dpkg-parsechangelog -S Version)"
    arch="$(dpkg-architecture -q DEB_HOST_ARCH)"
    deb="../{{name}}_${version}_${arch}.deb"
    rm -f "${deb}"
    dpkg-buildpackage -us -uc
    ls -lh "${deb}"
    echo "built ${deb}"
