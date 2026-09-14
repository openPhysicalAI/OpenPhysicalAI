# Offline wheelhouse: download only the exact official artifacts in requirements.lock.
# BASE_IMAGE may be a verified local image ID for an offline build. Record its
# source manifest/config digest and verify the ID before building.
ARG BASE_IMAGE=registry-1.docker.io/library/python@sha256:8a00ecb83ed9d0864dfd102a1bdb2067fda907ceb30bb86d09da9ee558b19590
FROM ${BASE_IMAGE} AS dependencies
COPY requirements.lock /build/requirements.lock
COPY wheelhouse/ /wheels/
RUN python3 -m pip install --no-cache-dir --no-deps --no-index --find-links=/wheels --require-hashes -r /build/requirements.lock

FROM ${BASE_IMAGE}
COPY --from=dependencies /usr/local /usr/local
COPY runtime_probe.py /opt/openphysicalai/runtime_probe.py
LABEL org.opencontainers.image.title="OpenPhysicalAI LeRobot preparation CPU runtime" \
      org.opencontainers.image.version="lerobot-0.4.4-cpu-v1" \
      org.opencontainers.image.description="Bounded dataset preparation and official Loader validation; not a full LeRobot policy-training environment"
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 \
    HF_HUB_OFFLINE=1 HF_DATASETS_OFFLINE=1 HF_HUB_DISABLE_TELEMETRY=1 \
    HF_HOME=/tmp/.cache/huggingface XDG_CACHE_HOME=/tmp/.cache \
    OMP_NUM_THREADS=2 MKL_NUM_THREADS=2
WORKDIR /tmp
USER 65532:65532
CMD ["python3", "/opt/openphysicalai/runtime_probe.py"]
