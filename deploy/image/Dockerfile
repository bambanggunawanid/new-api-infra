# One image for a whole release: server, bot, host tool and the files for the machine. One digest fixes them together.
#
# It only copies finished programs; deploy/image/build.sh puts them into the build folder. The base holds the C library
# and nothing to start: no shell, no package manager. It is pinned by digest, like everything else.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

COPY --chmod=0555 blance-server blance-bot blancectl /
# What blancectl puts on the machine: Compose file, nginx, units, scripts, Makefile, runbook.
COPY kit /kit

# The bot runs as 10002; the Compose file says so.
USER 10001:10001
WORKDIR /
ENTRYPOINT ["/blance-server"]
CMD ["serve"]
