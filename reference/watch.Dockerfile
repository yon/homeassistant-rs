FROM oven/bun:1.5.0-debian@sha256:5093ee12bc622d7a9bff71ead39a6f248e68d4161646ed6a208daa9464464709 AS bun
FROM ghcr.io/astral-sh/uv:0.14.0@sha256:63f073253f2826c7776cfd6072c08003422c4ada0ed87c7edc734ad2358f2c7f AS uv
FROM buildpack-deps:bookworm-scm@sha256:f72a59dae9cb6862c944362ab93ec2d99cda8d2b8dbbabfb4b0b8a2ae832ebae
COPY --from=bun /usr/local/bin/bun /usr/local/bin/bun
COPY --from=uv /uv /usr/local/bin/uv
COPY --chmod=0555 check.ts manifest.json requirements.lock /checker/
COPY --chmod=0444 strict/properties.ts /checker/strict/
RUN chmod 0555 /checker/strict
USER 65534:65534
WORKDIR /tmp
# Only the two result files cross the boundary. Keep diagnostic output on stderr.
ENTRYPOINT ["sh", "-ec", "bun /checker/check.ts \"$@\" >&2; if [ $# -eq 0 ]; then cat reference-result.json; else cat reference-candidate.json; printf '\\0'; cat reference-candidate.lock; fi", "probe"]
