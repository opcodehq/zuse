# Zuse Relay. The build context holds `zuse-relay`, built and tested away from
# the small host, and `web`, the browser app a pairing link opens.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home zuse
COPY zuse-relay /usr/local/bin/zuse-relay
COPY web /srv/web
RUN chmod 0555 /usr/local/bin/zuse-relay && chmod -R a+rX /srv/web
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/zuse-relay", "--assets=/srv/web"]
