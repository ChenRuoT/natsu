import { useEffect, useRef } from "react";
import { createGarden, type Garden } from "./hydrangeaField";

const FRAME_SECONDS = 1 / 24;

export function HydrangeaGarden({ paused }: { paused: boolean }) {
  const viewport = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const field = useRef<Garden | null>(null);

  useEffect(() => {
    const host = viewport.current;
    const surface = canvas.current;
    const ctx = surface?.getContext("2d");
    const cells = document.createElement("canvas");
    const cellContext = cells.getContext("2d");
    if (!host || !surface || !ctx || !cellContext) return;

    const garden = (field.current ??= createGarden());
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
    const forced = window.matchMedia("(forced-colors: active)");
    let pitch = 0;
    let lattice: CanvasPattern | null = null;
    let image: ImageData | undefined;
    let timer: number | undefined;

    const draw = () => {
      if (!image || !lattice) return;
      cellContext.putImageData(image, 0, 0);
      ctx.clearRect(0, 0, surface.width, surface.height);
      ctx.drawImage(cells, 0, 0, surface.width, surface.height);
      // Lit and idle cells share one mask anchored to the canvas origin.
      ctx.globalCompositeOperation = "destination-in";
      ctx.fillStyle = lattice;
      ctx.fillRect(0, 0, surface.width, surface.height);
      ctx.globalCompositeOperation = "source-over";
    };

    const resize = () => {
      const style = getComputedStyle(host);
      const density = window.devicePixelRatio || 1;
      // Whole device pixels per cell keep every face and gutter the same size.
      const size = parseFloat(style.getPropertyValue("--garden-pitch"));
      const nextPitch = Math.max(5, Math.round(size * density));
      const columns = Math.ceil((host.clientWidth * density) / nextPitch);
      const rows = Math.ceil((host.clientHeight * density) / nextPitch);
      if (!columns || !rows) return;
      const clearRows = Math.ceil(
        (parseFloat(style.getPropertyValue("--first-launch-titlebar-height")) *
          density) /
          nextPitch,
      );
      if (
        nextPitch === pitch &&
        columns === garden.columns &&
        rows === garden.rows
      )
        return;

      pitch = nextPitch;
      const gutter = Math.max(1, Math.round(pitch / 5));
      const tile = document.createElement("canvas");
      tile.width = tile.height = pitch;
      const tileContext = tile.getContext("2d");
      if (!tileContext) return;
      tileContext.beginPath();
      tileContext.roundRect(0, 0, pitch - gutter, pitch - gutter, pitch / 9);
      tileContext.fill();
      lattice = ctx.createPattern(tile, "repeat");

      if (columns !== garden.columns || rows !== garden.rows) {
        garden.resize(columns, rows, clearRows);
        if (reduced.matches) garden.settle();
      }
      cells.width = columns;
      cells.height = rows;
      image = new ImageData(
        garden.pixels as Uint8ClampedArray<ArrayBuffer>,
        columns,
        rows,
      );
      surface.width = columns * pitch;
      surface.height = rows * pitch;
      surface.style.width = `${surface.width / density}px`;
      surface.style.height = `${surface.height / density}px`;
      surface.dataset.pitch = String(pitch);
      surface.dataset.gutter = String(gutter);
      ctx.imageSmoothingEnabled = false;
      draw();
    };

    const light = (event: PointerEvent) => {
      if (timer === undefined) return;
      const box = surface.getBoundingClientRect();
      garden.touch(
        ((event.clientX - box.left) / box.width) * garden.columns,
        ((event.clientY - box.top) / box.height) * garden.rows,
      );
    };

    const dim = (event: PointerEvent) => {
      // A finger lifts where a mouse would leave the window.
      if (event.type === "pointerleave" || event.pointerType !== "mouse") {
        garden.leave();
      }
    };

    const syncPlayback = () => {
      window.clearInterval(timer);
      timer = undefined;
      if (document.hidden || forced.matches) return;
      if (reduced.matches) {
        garden.settle();
        draw();
        return;
      }
      if (paused) return;
      timer = window.setInterval(() => {
        garden.advance(FRAME_SECONDS);
        draw();
      }, FRAME_SECONDS * 1000);
    };

    const observer = new ResizeObserver(resize);
    observer.observe(host);
    resize();
    syncPlayback();
    const page = document.documentElement;
    window.addEventListener("pointermove", light, { passive: true });
    window.addEventListener("pointerup", dim);
    window.addEventListener("pointercancel", dim);
    page.addEventListener("pointerleave", dim);
    reduced.addEventListener("change", syncPlayback);
    forced.addEventListener("change", syncPlayback);
    document.addEventListener("visibilitychange", syncPlayback);
    return () => {
      window.clearInterval(timer);
      observer.disconnect();
      window.removeEventListener("pointermove", light);
      window.removeEventListener("pointerup", dim);
      window.removeEventListener("pointercancel", dim);
      page.removeEventListener("pointerleave", dim);
      reduced.removeEventListener("change", syncPlayback);
      forced.removeEventListener("change", syncPlayback);
      document.removeEventListener("visibilitychange", syncPlayback);
    };
  }, [paused]);

  return (
    <div ref={viewport} className="first-launch-garden" aria-hidden="true">
      <canvas ref={canvas} />
    </div>
  );
}
