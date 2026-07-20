/**
 * Supplies native dialog lifecycle methods that jsdom does not implement.
 * Application components continue to use the browser's real dialog API.
 */
Object.defineProperties(HTMLDialogElement.prototype, {
  showModal: {
    configurable: true,
    value(this: HTMLDialogElement) {
      if (this.open) throw new DOMException("The dialog is already open.", "InvalidStateError");
      this.open = true;
    }
  },
  close: {
    configurable: true,
    value(this: HTMLDialogElement, returnValue?: string) {
      if (!this.open) return;
      if (returnValue !== undefined) this.returnValue = returnValue;
      this.open = false;
      this.dispatchEvent(new Event("close"));
    }
  }
});

Object.defineProperty(window, "matchMedia", {
  configurable: true,
  writable: true,
  value: (query: string): MediaQueryList => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false
  })
});
