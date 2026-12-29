# What Bento adds to unkernel's Debian: sourced by its build, with $stage the root of the image, once its packages are in.
# They run as aarch64, whatever builds the image. mise finds the image's Node as one it installed for everyone.
fetch_verified "$NODE_URL" "$dl/node.tar.xz" "$NODE_SHA256"
fetch_verified "$MISE_URL" "$dl/mise.tar.xz" "$MISE_SHA256"
node_at="$stage/usr/local/share/mise/installs/node/$NODE_VERSION"
mkdir -p "$node_at" "$stage/etc/mise"
tar -xJf "$dl/node.tar.xz" -C "$node_at" --strip-components=1 --no-same-owner
tar -xJf "$dl/mise.tar.xz" -O mise/bin/mise > "$stage/usr/local/bin/mise"
chmod 755 "$stage/usr/local/bin/mise"
# unkernel's own `node` downloads another one when the PATH has none.
for command in node npm npx; do ln -s "/usr/local/share/mise/installs/node/$NODE_VERSION/bin/$command" "$stage/usr/local/bin/$command"; done
printf '[tools]\nnode = "%s"\n' "$NODE_VERSION" > "$stage/etc/mise/config.toml"
# Before unkernel's own, which would download them. Not `mise activate`: it runs at each prompt, on a slow CPU.
cat > "$stage/etc/profile.d/bento-mise.sh" <<'EOF'
case ":$PATH:" in
*":$HOME/.local/share/mise/shims:"*) ;;
*) export PATH="$HOME/.local/share/mise/shims:$PATH" ;;
esac
EOF
