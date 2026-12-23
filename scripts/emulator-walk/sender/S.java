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
                ExifInterface e = new ExifInterface(in);
                float[] ll = new float[2];
                boolean has = e.getLatLong(ll);
                Log.i("WalkSender", "has_latlong=" + has + " lat=" + ll[0] + " lon=" + ll[1]
                    + " raw_lat=" + e.getAttribute(ExifInterface.TAG_GPS_LATITUDE) + " " + e.getAttribute(ExifInterface.TAG_GPS_LATITUDE_REF)
                    + " raw_lon=" + e.getAttribute(ExifInterface.TAG_GPS_LONGITUDE) + " " + e.getAttribute(ExifInterface.TAG_GPS_LONGITUDE_REF)
                    + " alt=" + e.getAttribute(ExifInterface.TAG_GPS_ALTITUDE) + " date=" + e.getAttribute(ExifInterface.TAG_GPS_DATESTAMP));
            } catch (Exception e) {
                Log.i("WalkSender", "read failed " + e.getClass().getSimpleName());
            }
            finish();
            return;
        }
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("image/jpeg");
        i.putExtra(Intent.EXTRA_STREAM, uri);
        if ("1".equals(getIntent().getStringExtra("c"))) {
            // The way a gallery shares: through the system share sheet, with a read grant.
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            try {
                startActivity(Intent.createChooser(i, null));
            } catch (Exception e) {
                Log.i("WalkSender", "chooser failed " + e.getClass().getSimpleName());
            }
            finish();
            return;
        }
        // Its own clip: without one the system adds a read grant (and refuses an app that cannot give it),
        // so this is how an app shares a uri without any grant.
        i.setClipData(android.content.ClipData.newRawUri("", uri));
        // f=1: the sender asks for a read grant of its own for that clip, whatever it may read.
        if ("1".equals(getIntent().getStringExtra("f"))) {
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        }
        i.setClassName("dev.anyleap.companion", "dev.anyleap.companion.ui.share.ShareActivity");
        try {
            // i=1: the sender lets the receiving screen know who it is (Android 14 and later).
            if ("1".equals(getIntent().getStringExtra("i")) && android.os.Build.VERSION.SDK_INT >= 34) {
                startActivity(i, android.app.ActivityOptions.makeBasic().setShareIdentityEnabled(true).toBundle());
            } else {
                startActivity(i);
            }
        } catch (Exception e) {
            Log.i("WalkSender", "start failed " + e.getClass().getSimpleName());
        }
        finish();
    }
}
