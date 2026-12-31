package furlong;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

/**
 * A transparent surface above the game and a round button.
 *
 * Views can only be made in Java. Everything else happens in the native part of the
 * plugin, which draws on the surface. Touches that the native part does not want go on
 * to the view below, which is the game's.
 */
public final class Layer implements Runnable, SurfaceHolder.Callback, View.OnTouchListener,
        Application.ActivityLifecycleCallbacks {
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final int BUTTON_DP = 38;

    /** The surface is ready, has another size, or is gone (null). */
    private static native void onSurface(Object surface, int width, int height, float density);

    /** Returns whether the touch is for the interface. */
    private static native boolean onTouch(int action, int pointer, float x, float y);

    /** The button was tapped, or held down. */
    private static native void onButton(boolean held);

    private static Layer current;
    private static boolean visible;
    private static boolean button = true;
    private static float scale = 1f;

    private Activity activity;
    private SurfaceView surface;
    private TextView round;

    private Layer() {}

    /** Can be called on any thread. */
    public static void start(final Activity activity) {
        MAIN.post(new Runnable() {
            @Override
            public void run() {
                if (current == null) {
                    current = new Layer();
                    activity.getApplication().registerActivityLifecycleCallbacks(current);
                }
                current.attach(activity);
            }
        });
    }

    /** Shows or hides the surface and the button. Can be called on any thread. */
    public static void show(boolean visible, boolean button, float scale) {
        Layer.visible = visible;
        Layer.button = button;
        Layer.scale = scale;
        if (current != null) {
            MAIN.post(current);
        }
    }

    /** Applies what {@link #show} asked for. */
    @Override
    public void run() {
        if (surface != null) {
            surface.setVisibility(visible ? View.VISIBLE : View.GONE);
            round.setVisibility(button ? View.VISIBLE : View.GONE);
            float density = activity.getResources().getDisplayMetrics().density;
            int size = Math.round(BUTTON_DP * scale * density);
            ViewGroup.LayoutParams layout = round.getLayoutParams();
            if (layout != null && layout.width != size) {
                layout.width = size;
                layout.height = size;
                round.setLayoutParams(layout);
                round.setTextSize(17 * scale);
                // Back to its place, once it has the new size.
                activity.getWindow().getDecorView().requestLayout();
            }
        }
    }

    private void attach(Activity activity) {
        if (this.activity == activity) {
            return;
        }
        detach();
        this.activity = activity;
        surface = new SurfaceView(activity);
        surface.setZOrderOnTop(true);
        surface.getHolder().setFormat(PixelFormat.TRANSLUCENT);
        surface.getHolder().addCallback(this);
        surface.setOnTouchListener(this);
        surface.setVisibility(View.GONE);
        int all = ViewGroup.LayoutParams.MATCH_PARENT;
        activity.addContentView(surface, new FrameLayout.LayoutParams(all, all));

        float density = activity.getResources().getDisplayMetrics().density;
        int size = Math.round(BUTTON_DP * scale * density);
        round = new TextView(activity);
        round.setText("F");
        round.setTextColor(Color.rgb(251, 191, 36));
        round.setTextSize(17 * scale);
        round.setTypeface(Typeface.DEFAULT_BOLD);
        round.setGravity(Gravity.CENTER);
        round.setContentDescription("Furlong");
        GradientDrawable circle = new GradientDrawable();
        circle.setShape(GradientDrawable.OVAL);
        circle.setColor(Color.argb(190, 18, 22, 29));
        circle.setStroke(Math.round(1.5f * density), Color.argb(200, 251, 191, 36));
        round.setBackground(circle);
        round.setAlpha(0.8f);
        round.setOnTouchListener(new Dragging(activity));
        activity.addContentView(round, new FrameLayout.LayoutParams(size, size, Gravity.TOP | Gravity.START));
        run();
    }

    private void detach() {
        for (View view : new View[] {surface, round}) {
            if (view != null && view.getParent() instanceof ViewGroup) {
                ((ViewGroup) view.getParent()).removeView(view);
            }
        }
        activity = null;
        surface = null;
        round = null;
    }

    @Override
    public boolean onTouch(View view, MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_MOVE) {
            boolean ours = false;
            for (int i = 0; i < event.getPointerCount(); i++) {
                ours |= onTouch(action, event.getPointerId(i), event.getX(i), event.getY(i));
            }
            return ours;
        }
        int i = event.getActionIndex();
        return onTouch(action, event.getPointerId(i), event.getX(i), event.getY(i));
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (activity != null) {
            float density = activity.getResources().getDisplayMetrics().density;
            onSurface(holder.getSurface(), width, height, density);
        }
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        onSurface(null, 0, 0, 0);
    }

    @Override
    public void onActivityResumed(Activity activity) {
        // The game may start its activity anew. Others, for logging in or paying, are
        // left alone.
        if (this.activity == null || this.activity.getClass() == activity.getClass()) {
            attach(activity);
        }
    }

    @Override
    public void onActivityDestroyed(Activity activity) {
        if (this.activity == activity) {
            detach();
        }
    }

    @Override
    public void onActivityCreated(Activity activity, Bundle state) {}

    @Override
    public void onActivityStarted(Activity activity) {}

    @Override
    public void onActivityPaused(Activity activity) {}

    @Override
    public void onActivityStopped(Activity activity) {}

    @Override
    public void onActivitySaveInstanceState(Activity activity, Bundle state) {}

    /** Lets the button be tapped, held and dragged. Remembers where it was left. */
    private static final class Dragging
            implements View.OnTouchListener, View.OnLayoutChangeListener, Runnable {
        private final SharedPreferences saved;
        private final int slop;
        private View view;
        private float startX;
        private float startY;
        private boolean moved;
        private boolean held;

        Dragging(Activity activity) {
            saved = activity.getSharedPreferences("furlong", Context.MODE_PRIVATE);
            slop = ViewConfiguration.get(activity).getScaledTouchSlop();
            activity.getWindow().getDecorView().addOnLayoutChangeListener(this);
        }

        /** Puts the button at its place, which is a share of the room there is. */
        private void place(View view) {
            View parent = (View) view.getParent();
            if (parent == null || parent.getWidth() == 0) {
                return;
            }
            view.setX((parent.getWidth() - view.getWidth()) * saved.getFloat("x", 1f));
            view.setY((parent.getHeight() - view.getHeight()) * saved.getFloat("y", 0.62f));
        }

        @Override
        public void onLayoutChange(View decor, int l, int t, int r, int b, int ol, int ot, int or, int ob) {
            final Layer layer = current;
            if (layer != null && layer.round != null) {
                layer.round.post(new Runnable() {
                    @Override
                    public void run() {
                        if (layer.round != null) {
                            place(layer.round);
                        }
                    }
                });
            }
        }

        /** The button has been held down for a while. */
        @Override
        public void run() {
            if (!moved) {
                held = true;
                view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                onButton(true);
            }
        }

        @Override
        public boolean onTouch(View view, MotionEvent event) {
            this.view = view;
            float x = event.getRawX();
            float y = event.getRawY();
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    startX = x;
                    startY = y;
                    moved = false;
                    held = false;
                    MAIN.postDelayed(this, ViewConfiguration.getLongPressTimeout());
                    break;
                case MotionEvent.ACTION_MOVE:
                    if (!moved && !held && Math.hypot(x - startX, y - startY) > slop) {
                        moved = true;
                        MAIN.removeCallbacks(this);
                    }
                    View parent = (View) view.getParent();
                    if (moved && parent != null) {
                        float right = parent.getWidth() - view.getWidth();
                        float bottom = parent.getHeight() - view.getHeight();
                        view.setX(Math.max(0, Math.min(right, view.getX() + x - startX)));
                        view.setY(Math.max(0, Math.min(bottom, view.getY() + y - startY)));
                        startX = x;
                        startY = y;
                        saved.edit()
                                .putFloat("x", right > 0 ? view.getX() / right : 0)
                                .putFloat("y", bottom > 0 ? view.getY() / bottom : 0)
                                .apply();
                    }
                    break;
                case MotionEvent.ACTION_UP:
                    MAIN.removeCallbacks(this);
                    if (!moved && !held) {
                        view.performClick();
                        onButton(false);
                    }
                    break;
                case MotionEvent.ACTION_CANCEL:
                    MAIN.removeCallbacks(this);
                    break;
                default:
                    break;
            }
            return true;
        }
    }
}
