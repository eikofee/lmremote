FROM python:3.12-alpine
WORKDIR /app
COPY common /app/common
COPY hub /app/hub
ENV HUB_CONFIG=/data/hub.json
VOLUME /data
CMD ["python", "/app/hub/hub.py"]
