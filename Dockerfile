# LightTracker in a container: compiles the shipped Rust WebAssembly engine and builds the static site, then serves it
# with nginx.
#   docker build -t lighttracker .
#   docker run --rm -p 8080:80 lighttracker        then open http://localhost:8080

FROM node:22.23.4-bookworm-slim AS node-runtime

FROM rust:1.97.0-slim-bookworm AS build
COPY --from=node-runtime /usr/local/bin/node /usr/local/bin/node
COPY --from=node-runtime /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -s /usr/local/lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s /usr/local/lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx

ARG WASM_BINDGEN_VERSION=0.2.130
ARG BINARYEN_VERSION=132
ARG BINARYEN_SHA256_X86_64=195ddc94f9bc89f45abdabb0b9eea86023d727ba90eac8b35b80f2544fc30572
ARG BINARYEN_SHA256_AARCH64=c58562417836c5d0493d89bdefc434933bdc097db641b483df86bcfa557a107f
ENV RUSTUP_TOOLCHAIN=1.97.0
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown \
    && cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}"
RUN arch="$(uname -m)" \
    && case "$arch" in \
         x86_64) bin_arch="x86_64"; bin_sha256="${BINARYEN_SHA256_X86_64}" ;; \
         aarch64) bin_arch="aarch64"; bin_sha256="${BINARYEN_SHA256_AARCH64}" ;; \
         *) echo "unsupported architecture: $arch" >&2; exit 1 ;; \
       esac \
    && curl -fsSL --retry 3 -o /tmp/binaryen.tar.gz "https://github.com/WebAssembly/binaryen/releases/download/version_${BINARYEN_VERSION}/binaryen-version_${BINARYEN_VERSION}-${bin_arch}-linux.tar.gz" \
    && echo "${bin_sha256}  /tmp/binaryen.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/binaryen.tar.gz --strip-components=1 -C /usr/local "binaryen-version_${BINARYEN_VERSION}/bin/wasm-opt" "binaryen-version_${BINARYEN_VERSION}/lib" \
    && rm -f /tmp/binaryen.tar.gz \
    && rustc --version && wasm-bindgen --version && wasm-opt --version && node --version

WORKDIR /site
# Playwright drives the browser tests only; building the site needs no browser.
ENV PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1
ENV ASTRO_TELEMETRY_DISABLED=1
ENV DO_NOT_TRACK=1
COPY .npmrc package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

FROM nginx:1.30-alpine
# Serves the site as it was built. nginx's own table of types names every file the site holds (including application/wasm)
# except its manifest and its demo song. Files under _astro/ are named by their content, so a browser may keep them;
# every other file is checked again on each visit, so a new version reaches the page (whose offline worker then keeps it).
COPY <<'EOF' /etc/nginx/conf.d/default.conf
server {
    listen 80;
    root /usr/share/nginx/html;

    include /etc/nginx/mime.types;
    types {
        application/manifest+json webmanifest;
        audio/x-xm xm;
    }

    gzip on;
    gzip_types text/css application/javascript image/svg+xml application/manifest+json application/wasm text/plain;

    location / {
        add_header Cache-Control "no-cache";
    }

    location /_astro/ {
        add_header Cache-Control "public, max-age=31536000, immutable";
    }
}
EOF
COPY --from=build /site/web/dist /usr/share/nginx/html
EXPOSE 80
