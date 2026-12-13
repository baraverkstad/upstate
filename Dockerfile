FROM scratch
ARG TARGETPLATFORM
COPY ${TARGETPLATFORM}/upstate /usr/local/bin/upstate
CMD ["/usr/local/bin/upstate"]
