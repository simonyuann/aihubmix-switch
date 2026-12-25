import {
  createContext,
  useContext,
  useLayoutEffect,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { DRAG_REGION_ENABLED, DRAG_REGION_STYLE } from "@/lib/platform";

/** 由外壳提供。页头不可交互或没有页头时，遮罩仍可显示自绘窗口按钮。 */
export const WindowControlsContext = createContext<ReactNode>(null);
export const NO_DRAG = { WebkitAppRegion: "no-drag" } as CSSProperties;
const PAGE_HEADER_HEIGHT = 52;

/**
 * 页头下沿离窗口顶部多远。页头上方可能有环境变量警告条，得量实际位置，
 * 遮罩上复刻的窗口按钮才能和页头里的对齐。
 */
export function usePageHeaderBottom() {
  const [bottom, setBottom] = useState(PAGE_HEADER_HEIGHT);
  useLayoutEffect(() => {
    const header = document.querySelector("#content-area header");
    const measured = header?.getBoundingClientRect().bottom;
    if (measured) setBottom(measured);
  }, []);
  return bottom;
}

/**
 * 模态遮罩的子元素：遮罩盖住了页头，这一条铺到页头下沿，弹窗打开时照样能拖窗口，
 * 页头最右端的窗口按钮也在这里再放一份。
 * 放在遮罩里才收得到指针事件（Radix 把遮罩外的 body 设成 pointer-events: none），
 * 也自然排在弹窗内容下面。
 */
export function ModalDragStrip() {
  const windowControls = useContext(WindowControlsContext);
  const height = usePageHeaderBottom();
  if (!windowControls && !DRAG_REGION_ENABLED) return null;
  return (
    <div
      data-tauri-drag-region
      className="absolute inset-x-0 top-0"
      style={{ height, ...DRAG_REGION_STYLE }}
      // 不让 pointerdown 冒到 document：「点遮罩就关」的弹窗不能一拖窗口就关掉
      onPointerDown={(event) => event.stopPropagation()}
      // 同理不让焦点跑到遮罩里：焦点离开弹窗也算「点外面」
      onMouseDown={(event) => event.preventDefault()}
    >
      {windowControls && (
        // 让开页头 1px 下边框，和页头里的按钮严丝合缝，不然半透明遮罩下会有重影
        <div
          className="absolute bottom-px end-4 flex items-center gap-1"
          style={{ height: PAGE_HEADER_HEIGHT - 1, ...NO_DRAG }}
        >
          {windowControls}
        </div>
      )}
    </div>
  );
}
