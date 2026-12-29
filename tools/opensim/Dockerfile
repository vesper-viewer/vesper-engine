FROM mcr.microsoft.com/dotnet/sdk:8.0-bookworm-slim@sha256:1b955f179b02df4f0eb5fadedaa898cbe44d620a64aab52eec72c8e91d1355b5 AS build
ENV DOTNET_CLI_TELEMETRY_OPTOUT=1

WORKDIR /opensim
ADD --checksum=sha256:ff6262cbdb9defaac2946645c6573a3f0ccbae20b5de52ddcf21c2b00d7982f7 \
    https://codeload.github.com/opensim/opensim/tar.gz/1f4a6dd1d3ff653ecc2748a7764106c30ac4ef9d source.tar.gz
RUN --network=none tar -xzf source.tar.gz --strip-components=1 \
    && sh runprebuild.sh && dotnet build -c Release OpenSim.sln \
    && cp bin/OpenSim.ini.example bin/OpenSim.ini \
    && cp bin/config-include/StandaloneCommon.ini.example bin/config-include/StandaloneCommon.ini \
    && cp LICENSE.txt CONTRIBUTORS.txt bin/
# OpenSimulator disables its basic profile module when even an empty UserProfiles section exists.
RUN --network=none sed -i '/^\[UserProfiles\]$/d' bin/OpenSim.ini bin/OpenSimDefaults.ini

FROM mcr.microsoft.com/dotnet/runtime:8.0-bookworm-slim@sha256:21b0f8ba67bef2f121781d17a8e21956aeaa2d8da8e4b5db0da1ea8f91e2b6a1 AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends curl libgdiplus libsqlite3-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build --chown=app:app /opensim/bin /opensim/bin

WORKDIR /opensim/bin
COPY Estate.ini Estates/
COPY Region.ini Regions/
USER app
CMD ["dotnet", "OpenSim.dll", "-console=basic"]

FROM runtime AS friends
USER root
RUN apt-get update && apt-get install -y --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
USER app
RUN sed -i '/^\[Messaging\]$/a OfflineMessageModule = OfflineMessageModule\nOfflineMessageURL = http://127.0.0.1:9010' OpenSim.ini
COPY offline.py .

# Synthetic users have no uploaded pictures. Give known accounts a stable image
# ID for the loopback image fixture without changing the normal region.
FROM build AS picture-build
RUN --network=none set -eu; \
    profile=OpenSim/Region/CoreModules/Avatar/Profile/BasicProfileModule.cs; \
    test "$(grep -c '^[[:space:]]*image = UUID\.Zero;' "$profile")" = 1; \
    sed -i 's/^\([[:space:]]*image = \)UUID\.Zero;/\1account == null ? UUID.Zero : avatarID;/' "$profile"; \
    grep -q 'image = account == null ? UUID.Zero : avatarID;' "$profile"; \
    dotnet build --no-restore --configuration Release OpenSim.sln

FROM friends AS pictures
COPY --from=picture-build --chown=app:app /opensim/bin/OpenSim.Region.CoreModules.dll /opensim/bin/

# OpenSimulator has no display names and always reports the account name as the default.
FROM build AS names-build
RUN --network=none set -eu; \
    caps=OpenSim/Region/ClientStack/Linden/Caps/BunchOfCaps/BunchOfCaps.cs; \
    sed -i -e 's/AddElem("display_name", fullname, lsl)/AddElem("display_name", ud.FirstName == "Cal" ? "Calliope 海" : fullname, lsl)/' \
        -e 's/AddElem("is_display_name_default", true, lsl)/AddElem("is_display_name_default", ud.FirstName != "Cal", lsl)/' "$caps"; \
    test "$(grep -c 'ud.FirstName [!=]= "Cal"' "$caps")" = 2; \
    dotnet build --no-restore --configuration Release OpenSim.sln

FROM runtime AS names
COPY --from=names-build --chown=app:app /opensim/bin/OpenSim.Region.ClientStack.LindenCaps.dll /opensim/bin/

# A neighbor of Welcome Area and a distant region. The map keeps listing Mesa after it goes offline.
FROM runtime AS travel
COPY Travel.ini Regions/
RUN sed -i '/^\[GridService\]$/a Region_Mesa = "Persistent"' config-include/StandaloneCommon.ini \
    && grep -q '^Region_Mesa' config-include/StandaloneCommon.ini

FROM runtime AS default
