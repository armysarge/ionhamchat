FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    libdbus-1-3 libglib2.0-0t64 libgssapi-krb5-2 libbrotli1
ADD data2g.tar.gz /opt/
COPY hosts.sh /opt/hosts.sh
RUN apt-get update && apt-get install -y --no-install-recommends python3-numpy
COPY channel.py hf_channel.py /opt/
USER nobody
ENV HOME=/tmp CHANNEL=clean
ENTRYPOINT ["bash", "/opt/hosts.sh"]
