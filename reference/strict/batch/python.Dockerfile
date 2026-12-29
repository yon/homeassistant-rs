FROM python:3.14.11-slim-bookworm@sha256:4d84f2ac464feeb211ba2fdc3e8766446938404b01ab71b16171404119d20b85
COPY requirements.txt /tmp/requirements.txt
RUN python -m venv /env && /env/bin/pip install --disable-pip-version-check --require-hashes --only-binary=:all: --no-cache-dir -r /tmp/requirements.txt
WORKDIR /case
COPY --chmod=0444 test_unit_conversion.py /case/tests/util/test_unit_conversion.py
COPY --chmod=0444 plugin.py unit_conversion.py /trusted/
RUN chmod 0555 /trusted /case/tests /case/tests/util
USER 65534:65534
ENV PYTEST_DISABLE_PLUGIN_AUTOLOAD=1
ENTRYPOINT ["/env/bin/python", "-IB", "/trusted/plugin.py"]
