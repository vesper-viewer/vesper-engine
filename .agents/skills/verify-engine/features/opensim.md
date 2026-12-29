# Verify the local OpenSimulator region

Run this check when you change `tools/opensim`. Start Docker with the Compose plugin. Run the block in Bash from the repository root. The first build downloads OpenSimulator and its dependencies. The running region needs no account or external network. The image removes the empty `UserProfiles` sections in the two simulator configuration files so the built-in basic profile module can answer requests without a separate profile service.

```bash
(
	set -eu
	cd tools/opensim
	export COMPOSE_PROJECT_NAME=vesper-sim-$$
	export COMPOSE_FILE=compose.yaml
	trap 'docker compose down -v --rmi local' EXIT
	docker compose up --build --wait
	region=$(docker compose ps -q region)
	docker inspect --format '{{.State.Health.Status}} network={{.HostConfig.NetworkMode}} published={{json .NetworkSettings.Ports}} mounts={{json .Mounts}}' "$region"
	docker exec "$region" sh -ec 'test -s OpenSim.db && grep -F "Basic Profile Module enabled" OpenSim.log && grep " 00000000:2328 " /proc/net/udp'
	docker run --rm --network "container:$region" "$(docker inspect --format '{{.Image}}' "$region")" curl -fsS http://127.0.0.1:9000/simstatus
	printf '\n'
	printf 'show regions\nshutdown\n' | docker attach "$region"
	docker logs "$region" 2>&1 | grep -E 'RegionReady|^Welcome Area |Shutdown processing'
	docker inspect --format 'Exit {{.State.ExitCode}}' "$region"
)
```

Expect `healthy network=none published={} mounts=[]`. The region must report Welcome Area ready at 1000,1000 and bind UDP port 9000, shown as `2328` in hexadecimal. The second container shares the region's loopback interface and should print `OK`.

Check for a completed shutdown and `Exit 0`. The exit trap removes this project's containers, volumes and local image. Run the block again to verify a fresh start. Restarting a stopped container retains its database and earlier startup messages. This checks region readiness only. It does not test chat delivery.

## Check the optional Mac configuration

From the repository root, run `docker compose -f tools/opensim/compose.yaml -f tools/opensim/compose.mac.yaml config`. This prints the configuration without starting a region. Check that both TCP and UDP publish only on `127.0.0.1:9000`. The Mac override uses a bridge so the iPhone simulator can connect. It does not guarantee outbound isolation.

## Optional display name fixture

OpenSimulator reports every display name as not set. `compose.names.yaml` selects the `names` target, which replaces only the capabilities assembly so that an avatar called Cal has the chosen name `Calliope 海`. The [display name checks](names.md) use it.

## Optional picture fixture

Add `-f tools/opensim/compose.pictures.yaml` after the base Compose file when testing visible friend pictures. The `pictures` target extends `friends`. It replaces only the fixture's core modules assembly with a synthetic Second Life image ID for known accounts, equal to that account's UUID. An unknown account and the first life image keep a nil ID. The default and friends targets use the original module.

Create two disposable accounts in the isolated region. Request the second avatar's properties as the first. Check the returned `image_id` against the second avatar, then repeat for a missing avatar and expect a nil ID. This region tests only the image ID. No image is uploaded. For a complete transfer, use a loopback fixture that serves the seed and `GetTexture` on the login origin, including the same port. The client rejects a texture endpoint on a different port. Follow the [picture checks](friends.md#visible-friend-pictures) for the asset transfer and use the same project cleanup as above.
