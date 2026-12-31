package furlong.test;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Shader;
import android.os.Bundle;
import android.util.Log;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;

import com.unity3d.player.UnityPlayer;

/** Something like a game: a picture on a surface, and a log of the touches it gets. */
public class MainActivity extends Activity implements SurfaceHolder.Callback {
    static {
        System.loadLibrary("furlong_test");
    }

    private native void start(String files);

    private native void command(String command);

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        SurfaceView view = new SurfaceView(this);
        view.getHolder().addCallback(this);
        setContentView(view);
        UnityPlayer.currentActivity = this;
        start(getFilesDir().getPath());
        onNewIntent(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        String command = intent.getStringExtra("do");
        if (command != null) {
            command(command);
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        Log.i("FurlongTest", "the game was touched: " + MotionEvent.actionToString(event.getAction()));
        return true;
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {}

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        Canvas canvas = holder.lockCanvas();
        Paint paint = new Paint();
        paint.setShader(new LinearGradient(0, 0, 0, height * 0.35f,
                Color.rgb(125, 170, 210), Color.rgb(160, 205, 245), Shader.TileMode.CLAMP));
        canvas.drawRect(0, 0, width, height * 0.35f, paint);
        paint.setShader(null);
        for (int i = 0; i < 12; i++) {
            paint.setColor(i % 2 == 0 ? Color.rgb(108, 168, 76) : Color.rgb(98, 156, 68));
            canvas.drawRect(0, height * (0.35f + i * 0.055f), width, height * (0.41f + i * 0.055f), paint);
        }
        paint.setColor(Color.WHITE);
        canvas.drawRect(0, height * 0.42f, width, height * 0.428f, paint);
        paint.setTextSize(width * 0.03f);
        paint.setColor(Color.argb(160, 255, 255, 255));
        canvas.drawText("Test app, not the game", width * 0.03f, height * 0.985f, paint);
        holder.unlockCanvasAndPost(canvas);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {}
}
