package test.walk.sender;

import android.app.Activity;
import android.content.Intent;
import android.media.ExifInterface;
import android.net.Uri;
import android.os.Bundle;
import android.util.Log;
import java.io.InputStream;

/**
 * A test-only app, built only in the emulator workflow. With `m=read` it reads the uri itself and
 * logs whether the copy it got still carries a location (what Android hands an app that has no
 * location permission). Otherwise it shares the uri it is given; `g=1` adds a read grant.
 */
public class S extends Activity {
    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        Uri uri = Uri.parse(getIntent().getStringExtra("u"));
        if ("read".equals(getIntent().getStringExtra("m"))) {
            try (InputStream in = getContentResolver().openInputStream(uri)) {
                float[] ll = new float[2];
                Log.i("WalkSender", "gps=" + new ExifInterface(in).getLatLong(ll));
            } catch (Exception e) {
                Log.i("WalkSender", "read failed " + e.getClass().getSimpleName());
            }
            finish();
            return;
        }
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("image/jpeg");
        i.putExtra(Intent.EXTRA_STREAM, uri);
        i.setClassName("dev.anyleap.companion", "dev.anyleap.companion.ui.share.ShareActivity");
        if ("1".equals(getIntent().getStringExtra("g"))) i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        try {
            startActivity(i);
        } catch (Exception e) {
            Log.i("WalkSender", "start failed " + e.getClass().getSimpleName());
        }
        finish();
    }
}
