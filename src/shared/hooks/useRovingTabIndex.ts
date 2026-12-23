import {
  useCallback,
  useRef,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";

export type RovingOrientation = "horizontal" | "vertical" | "both";

export type UseRovingTabIndexOptions<T> = {
  items: readonly T[];
  activeId: T | null | undefined;
  onSelect: (id: T) => void;
  orientation?: RovingOrientation;
  loop?: boolean;
  isDisabled?: (id: T) => boolean;
};

export type RovingItemOptions = {
  disabled?: boolean;
  onKeyDown?: (event: ReactKeyboardEvent<HTMLElement>) => void;
};

export type RovingItemProps = {
  ref: (el: HTMLElement | null) => void;
  tabIndex: 0 | -1;
  onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
};

function findNextEnabledIndex<T>(
  items: readonly T[],
  startIndex: number,
  delta: 1 | -1,
  loop: boolean,
  isDisabled?: (id: T) => boolean,
): number {
  const count = items.length;
  if (count === 0) return -1;
  let index = startIndex;
  for (let step = 0; step < count; step += 1) {
    index += delta;
    if (loop) {
      index = (index + count) % count;
    } else if (index < 0 || index >= count) {
      return -1;
    }
    if (!isDisabled?.(items[index])) return index;
  }
  return -1;
}

function findBoundaryEnabledIndex<T>(
  items: readonly T[],
  fromEnd: boolean,
  isDisabled?: (id: T) => boolean,
): number {
  if (fromEnd) {
    for (let i = items.length - 1; i >= 0; i -= 1) {
      if (!isDisabled?.(items[i])) return i;
    }
    return -1;
  }
  for (let i = 0; i < items.length; i += 1) {
    if (!isDisabled?.(items[i])) return i;
  }
  return -1;
}

/**
 * Manages roving `tabIndex` and Arrow/Home/End keyboard navigation for custom
 * composite widgets (`role="radiogroup"`, `role="tablist"`).
 */
export function useRovingTabIndex<T>({
  items,
  activeId,
  onSelect,
  orientation = "horizontal",
  loop = true,
  isDisabled,
}: UseRovingTabIndexOptions<T>) {
  const nodesRef = useRef(new Map<T, HTMLElement>());
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const onSelectRef = useRef(onSelect);
  onSelectRef.current = onSelect;
  const isDisabledRef = useRef(isDisabled);
  isDisabledRef.current = isDisabled;

  const firstEnabledIndex = findBoundaryEnabledIndex(items, false, isDisabled);
  const activeIndex =
    activeId !== null && activeId !== undefined ? items.indexOf(activeId) : -1;
  const tabStopId =
    activeIndex >= 0 && !isDisabled?.(items[activeIndex])
      ? items[activeIndex]
      : firstEnabledIndex >= 0
        ? items[firstEnabledIndex]
        : undefined;

  const setItemRef = useCallback(
    (id: T) => (el: HTMLElement | null) => {
      if (el) nodesRef.current.set(id, el);
      else nodesRef.current.delete(id);
    },
    [],
  );

  const getTabIndex = (id: T, disabled = false): 0 | -1 => {
    if (disabled || isDisabled?.(id)) return -1;
    return tabStopId !== undefined && Object.is(id, tabStopId) ? 0 : -1;
  };

  const handleKeyDown = useCallback(
    (id: T, event: ReactKeyboardEvent<HTMLElement>) => {
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      const list = itemsRef.current;
      if (list.length === 0) return;

      const allowHorizontal =
        orientation === "horizontal" || orientation === "both";
      const allowVertical =
        orientation === "vertical" || orientation === "both";

      let targetIndex = -1;
      const currentIndex = list.indexOf(id);

      if (
        (allowHorizontal && event.key === "ArrowRight") ||
        (allowVertical && event.key === "ArrowDown")
      ) {
        targetIndex = findNextEnabledIndex(
          list,
          currentIndex >= 0 ? currentIndex : -1,
          1,
          loop,
          isDisabledRef.current,
        );
      } else if (
        (allowHorizontal && event.key === "ArrowLeft") ||
        (allowVertical && event.key === "ArrowUp")
      ) {
        targetIndex = findNextEnabledIndex(
          list,
          currentIndex >= 0 ? currentIndex : 0,
          -1,
          loop,
          isDisabledRef.current,
        );
      } else if (event.key === "Home") {
        targetIndex = findBoundaryEnabledIndex(
          list,
          false,
          isDisabledRef.current,
        );
      } else if (event.key === "End") {
        targetIndex = findBoundaryEnabledIndex(
          list,
          true,
          isDisabledRef.current,
        );
      } else {
        return;
      }

      event.preventDefault();
      if (targetIndex < 0) return;
      const nextId = list[targetIndex];
      nodesRef.current.get(nextId)?.focus();
      onSelectRef.current(nextId);
    },
    [orientation, loop],
  );

  const getItemProps = (
    id: T,
    options?: RovingItemOptions,
  ): RovingItemProps => ({
    ref: setItemRef(id),
    tabIndex: getTabIndex(id, options?.disabled),
    onKeyDown: (event) => {
      handleKeyDown(id, event);
      options?.onKeyDown?.(event);
    },
  });

  return {
    tabStopId,
    setItemRef,
    getTabIndex,
    handleKeyDown,
    getItemProps,
  };
}
