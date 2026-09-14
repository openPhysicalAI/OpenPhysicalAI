FROM nvcr.io/nvidia/isaac-sim@sha256:f3563cb2ba0c18af0b2fb321360dcb73a917b899f879e3213623d6bee484fa54
# The official image includes imageio and cv2, but no browser-compatible H.264 encoder.
# This isolated image adds only the ffmpeg wheel. Do not install into the host Python.
RUN /isaac-sim/python.sh -m pip install --no-cache-dir imageio-ffmpeg==0.6.0
