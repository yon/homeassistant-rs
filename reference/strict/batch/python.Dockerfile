FROM python:3.14.11-slim-bookworm@sha256:4d84f2ac464feeb211ba2fdc3e8766446938404b01ab71b16171404119d20b85
COPY requirements.txt /tmp/requirements.txt
RUN python -m venv /env && /env/bin/pip install --disable-pip-version-check --require-hashes --only-binary=:all: --no-cache-dir -r /tmp/requirements.txt
WORKDIR /case
ARG TEST_TARGET
COPY --chmod=0444 test.py /case/${TEST_TARGET}
COPY --chmod=0444 bindings/*.py /trusted/
RUN find /case /trusted -type d -exec chmod 0555 {} +
USER 65534:65534
ENV PYTEST_DISABLE_PLUGIN_AUTOLOAD=1
ENTRYPOINT ["/env/bin/python", "-IB", "/trusted/plugin.py"]
