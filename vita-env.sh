# Environment for the Rust/Vita build (hard-float VitaSDK). Use inside WSL Ubuntu:
#   source ./vita-env.sh
export VITASDK="${VITASDK:-$HOME/vitasdk-hf}"
export PATH="$VITASDK/bin:$HOME/.cargo/bin:$PATH"
