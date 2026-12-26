//! Lets our wasm module load inside cpal's AudioWorklet.
//!
//! cpal's worklet imports the whole wasm-bindgen module, and with it wasm-bindgen-rayon's worker
//! helper, which at load time waits for a message on `self`. An AudioWorklet's global scope has
//! neither `self` nor `addEventListener`, so the import throws and no sound plays. Before the
//! first module of each AudioWorklet, this loads a small module that adds them (the listener
//! never fires there). cpal creates the AudioContext and loads its worklet itself, hence the
//! wrapper around `AudioWorklet.prototype.addModule`.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
const SHIM = `
globalThis.self ??= globalThis;
globalThis.addEventListener ??= () => {};
globalThis.removeEventListener ??= () => {};
`;

export function install_worklet_shim() {
    if (typeof AudioWorklet === "undefined" || AudioWorklet.prototype.__wavalyzeShim) {
        return;
    }
    const addModule = AudioWorklet.prototype.addModule;
    const shimUrl = URL.createObjectURL(new Blob([SHIM], { type: "text/javascript" }));
    const shimmed = new WeakSet();
    AudioWorklet.prototype.addModule = async function (url, options) {
        if (!shimmed.has(this)) {
            shimmed.add(this);
            await addModule.call(this, shimUrl);
        }
        return addModule.call(this, url, options);
    };
    AudioWorklet.prototype.__wavalyzeShim = true;
}
"#)]
extern "C" {
    /// Install the wrapper; does nothing when already installed or without AudioWorklet.
    pub fn install_worklet_shim();
}
