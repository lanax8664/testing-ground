# Environment for the Rust/Vita build (hard-float VitaSDK, target armv7-sony-vita-newlibeabihf).
#   source ./vita-env.sh
# Prefers the Linux laptop SDK at /usr/local/vitasdk (checked hard-float: --with-float=hard, neon); falls back to the old WSL path.
if [[ -z "${VITASDK:-}" ]]; then
    if [[ -x /usr/local/vitasdk/bin/arm-vita-eabi-gcc ]]; then export VITASDK=/usr/local/vitasdk
    else export VITASDK="$HOME/vitasdk-hf"; fi
fi
export PATH="$VITASDK/bin:$HOME/.cargo/bin:$PATH"
