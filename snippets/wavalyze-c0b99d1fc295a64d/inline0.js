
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
