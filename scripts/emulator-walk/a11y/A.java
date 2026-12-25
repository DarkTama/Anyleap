package test.walk.a11y;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation;
import android.app.UiAutomation;
import android.graphics.Rect;
import android.os.Bundle;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import java.util.ArrayList;
import java.util.List;

/**
 * Minimal instrumentation helper for the emulator walk: inspects active windows/nodes and
 * invokes accessibility actions directly. Uses made-up test data only.
 */
public class A extends Instrumentation {
    private Bundle args;

    @Override
    public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        this.args = arguments != null ? arguments : new Bundle();
        start();
    }

    @Override
    public void onStart() {
        List<String> lines = new ArrayList<>();
        try {
            UiAutomation ui = getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
            AccessibilityServiceInfo info = ui.getServiceInfo();
            if (info != null) {
                info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                        | AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS;
                ui.setServiceInfo(info);
            }
            String op = arg("op", "dump");
            if ("act".equals(op)) {
                doAct(ui, lines);
            } else {
                doDump(ui, lines);
            }
        } catch (Throwable t) {
            lines.add("ERR " + t.getClass().getSimpleName() + ": " + t.getMessage());
        }
        sendLines(lines);
        Bundle res = new Bundle();
        res.putString("count", String.valueOf(lines.size()));
        finish(Activity.RESULT_OK, res);
    }

    private String arg(String key, String fallback) {
        String v = args.getString(key);
        return v != null ? v : fallback;
    }

    private void sendLines(List<String> lines) {
        StringBuilder buf = new StringBuilder();
        int n = 0;
        for (String line : lines) {
            if (n > 0) buf.append('\n');
            buf.append(line);
            n++;
            if (n >= 10 || buf.length() > 3000) {
                Bundle b = new Bundle();
                b.putString("chunk", buf.toString());
                sendStatus(0, b);
                buf.setLength(0);
                n = 0;
            }
        }
        if (n > 0) {
            Bundle b = new Bundle();
            b.putString("chunk", buf.toString());
            sendStatus(0, b);
        }
    }

    private List<AccessibilityNodeInfo> roots(UiAutomation ui, List<String> lines) {
        List<AccessibilityNodeInfo> out = new ArrayList<>();
        List<AccessibilityWindowInfo> wins = ui.getWindows();
        if (wins != null && !wins.isEmpty()) {
            for (AccessibilityWindowInfo w : wins) {
                Rect r = new Rect();
                w.getBoundsInScreen(r);
                AccessibilityNodeInfo root = w.getRoot();
                String pkg = root != null && root.getPackageName() != null ? root.getPackageName().toString() : "";
                if (lines != null) {
                    CharSequence title = w.getTitle();
                    lines.add("WIN type=" + w.getType()
                            + " layer=" + w.getLayer()
                            + " active=" + w.isActive()
                            + " focused=" + w.isFocused()
                            + " pkg=" + pkg
                            + " title=" + clean(title)
                            + " bounds=" + bounds(r));
                }
                if (root != null && !"com.android.systemui".equals(pkg)) {
                    out.add(root);
                }
            }
        }
        if (out.isEmpty()) {
            AccessibilityNodeInfo active = ui.getRootInActiveWindow();
            if (active != null) {
                if (lines != null) {
                    lines.add("WIN activeRoot pkg=" + clean(active.getPackageName()));
                }
                out.add(active);
            }
        }
        return out;
    }

    private void doDump(UiAutomation ui, List<String> lines) {
        List<AccessibilityNodeInfo> rs = roots(ui, lines);
        int[] count = new int[]{0};
        for (AccessibilityNodeInfo r : rs) {
            walkDump(r, 0, count, lines);
        }
    }

    private void walkDump(AccessibilityNodeInfo n, int depth, int[] count, List<String> lines) {
        if (n == null || depth > 40 || count[0] >= 120) return;
        String t = clean(n.getText());
        String d = clean(n.getContentDescription());
        String id = shortId(n.getViewIdResourceName());
        boolean interesting = !t.isEmpty() || !d.isEmpty() || !id.isEmpty()
                || n.isClickable() || n.isLongClickable() || n.isFocused() || n.isSelected() || n.isChecked();
        if (interesting) {
            Rect r = new Rect();
            n.getBoundsInScreen(r);
            String cls = shortCls(n.getClassName());
            lines.add("NODE d=" + depth
                    + " pkg=" + clean(n.getPackageName())
                    + " cls=" + cls
                    + " id=" + id
                    + " bounds=" + bounds(r)
                    + " click=" + n.isClickable()
                    + " long=" + n.isLongClickable()
                    + " focus=" + n.isFocusable()
                    + " foc=" + n.isFocused()
                    + " sel=" + n.isSelected()
                    + " chk=" + n.isChecked()
                    + " en=" + n.isEnabled()
                    + " vis=" + n.isVisibleToUser()
                    + " act=" + actions(n)
                    + " text=" + t
                    + " desc=" + d);
            count[0]++;
        }
        int c = n.getChildCount();
        for (int i = 0; i < c; i++) {
            walkDump(n.getChild(i), depth + 1, count, lines);
        }
    }

    private void doAct(UiAutomation ui, List<String> lines) {
        String actionName = arg("action", "click");
        String by = arg("by", "bounds");
        String val = arg("val", "");
        int index = 0;
        int up = 0;
        try {
            index = Integer.parseInt(arg("index", "0"));
            up = Integer.parseInt(arg("up", "0"));
        } catch (NumberFormatException ignored) {
        }
        int code;
        if ("longclick".equals(actionName)) {
            code = AccessibilityNodeInfo.ACTION_LONG_CLICK;
        } else if ("focus".equals(actionName)) {
            code = AccessibilityNodeInfo.ACTION_FOCUS;
        } else if ("select".equals(actionName)) {
            code = AccessibilityNodeInfo.ACTION_SELECT;
        } else if ("scroll_fwd".equals(actionName)) {
            code = AccessibilityNodeInfo.ACTION_SCROLL_FORWARD;
        } else {
            code = AccessibilityNodeInfo.ACTION_CLICK;
        }
        boolean onlyUnselected = "true".equals(arg("only_unselected", "false"));
        List<AccessibilityNodeInfo> matches = new ArrayList<>();
        int lastWins = 0;
        int lastRoots = 0;
        int[] nodeCount = new int[]{0};
        int tries = 0;
        for (int attempt = 0; attempt < 15 && matches.size() <= index; attempt++) {
            tries = attempt + 1;
            matches.clear();
            nodeCount[0] = 0;
            List<AccessibilityWindowInfo> wins = ui.getWindows();
            lastWins = wins != null ? wins.size() : -1;
            List<AccessibilityNodeInfo> rs = roots(ui, null);
            lastRoots = rs.size();
            for (AccessibilityNodeInfo r : rs) {
                collectMatches(r, by, val, onlyUnselected, 0, nodeCount, matches);
            }
            if (matches.size() <= index) {
                try {
                    Thread.sleep(200);
                } catch (InterruptedException ignored) {
                    break;
                }
            }
        }
        if (matches.size() <= index) {
            lines.add("ACT ok=false reason=not_found matches=" + matches.size()
                    + " tries=" + tries + " wins=" + lastWins + " roots=" + lastRoots
                    + " nodes=" + nodeCount[0] + " by=" + by + " val=" + val);
            return;
        }
        AccessibilityNodeInfo target = matches.get(index);
        for (int i = 0; i < up && target.getParent() != null; i++) {
            target = target.getParent();
        }
        if ("true".equals(arg("auto_parent", "false")) && code == AccessibilityNodeInfo.ACTION_CLICK && !target.isClickable()) {
            AccessibilityNodeInfo cur = target;
            for (int i = 0; i < 5 && cur != null; i++) {
                if (cur.isClickable()) {
                    target = cur;
                    break;
                }
                cur = cur.getParent();
            }
        }
        boolean ok = target.performAction(code);
        Rect r = new Rect();
        target.getBoundsInScreen(r);
        lines.add("ACT ok=" + ok
                + " action=" + actionName
                + " matches=" + matches.size()
                + " up=" + up
                + " cls=" + shortCls(target.getClassName())
                + " id=" + shortId(target.getViewIdResourceName())
                + " bounds=" + bounds(r)
                + " click=" + target.isClickable()
                + " long=" + target.isLongClickable()
                + " act=" + actions(target));
    }

    private void collectMatches(AccessibilityNodeInfo n, String by, String val, boolean onlyUnselected, int depth, int[] nodeCount, List<AccessibilityNodeInfo> out) {
        if (n == null || depth > 40) return;
        nodeCount[0]++;
        boolean hit = false;
        if ("bounds".equals(by)) {
            Rect r = new Rect();
            n.getBoundsInScreen(r);
            hit = bounds(r).equals(val);
        } else if ("desc".equals(by)) {
            String d = clean(n.getContentDescription());
            hit = !val.isEmpty() && d.startsWith(val);
        } else if ("media_tile".equals(by)) {
            String d = clean(n.getContentDescription()).toLowerCase();
            hit = d.startsWith("photo taken") || d.startsWith("video taken");
        } else if ("text".equals(by)) {
            String t = clean(n.getText());
            hit = t.equals(val);
        } else if ("rid".equals(by)) {
            String id = n.getViewIdResourceName() != null ? n.getViewIdResourceName() : "";
            hit = !val.isEmpty() && id.contains(val);
        }
        if (hit && onlyUnselected && isTileSelected(n)) {
            hit = false;
        }
        if (hit) out.add(n);
        int c = n.getChildCount();
        for (int i = 0; i < c; i++) {
            collectMatches(n.getChild(i), by, val, onlyUnselected, depth + 1, nodeCount, out);
        }
    }

    private static boolean isTileSelected(AccessibilityNodeInfo n) {
        if (n.isSelected() || n.isChecked()) return true;
        AccessibilityNodeInfo root = n;
        AccessibilityNodeInfo cur = n;
        for (int i = 0; i < 3 && cur != null; i++) {
            if (cur.isClickable()) {
                root = cur;
                break;
            }
            cur = cur.getParent();
        }
        return hasSelectedMarker(root, 0);
    }

    private static boolean hasSelectedMarker(AccessibilityNodeInfo n, int depth) {
        if (n == null || depth > 4) return false;
        String d = clean(n.getContentDescription()).toLowerCase();
        String t = clean(n.getText()).toLowerCase();
        if ("selected".equals(d) || "selected".equals(t) || n.isSelected() || n.isChecked()) return true;
        int c = n.getChildCount();
        for (int i = 0; i < c; i++) {
            if (hasSelectedMarker(n.getChild(i), depth + 1)) return true;
        }
        return false;
    }

    private static String bounds(Rect r) {
        return "[" + r.left + "," + r.top + "][" + r.right + "," + r.bottom + "]";
    }

    private static String actions(AccessibilityNodeInfo n) {
        StringBuilder sb = new StringBuilder();
        for (AccessibilityNodeInfo.AccessibilityAction a : n.getActionList()) {
            int id = a.getId();
            String s;
            switch (id) {
                case AccessibilityNodeInfo.ACTION_FOCUS: s = "F"; break;
                case AccessibilityNodeInfo.ACTION_SELECT: s = "S"; break;
                case AccessibilityNodeInfo.ACTION_CLICK: s = "C"; break;
                case AccessibilityNodeInfo.ACTION_LONG_CLICK: s = "LC"; break;
                case AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS: s = "AF"; break;
                case AccessibilityNodeInfo.ACTION_SCROLL_FORWARD: s = "SF"; break;
                case AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD: s = "SB"; break;
                default:
                    if (id > 0x01000000) continue;
                    s = String.valueOf(id);
            }
            if (sb.length() > 0) sb.append(',');
            sb.append(s);
        }
        return sb.toString();
    }

    private static String shortId(String id) {
        if (id == null) return "";
        int i = id.indexOf('/');
        return i >= 0 ? id.substring(i + 1) : id;
    }

    private static String shortCls(CharSequence c) {
        if (c == null) return "";
        String s = c.toString();
        int i = s.lastIndexOf('.');
        return i >= 0 ? s.substring(i + 1) : s;
    }

    private static String clean(CharSequence cs) {
        if (cs == null) return "";
        String s = cs.toString().replace('\n', ' ').replace('\r', ' ');
        return s.length() > 80 ? s.substring(0, 80) : s;
    }
}
