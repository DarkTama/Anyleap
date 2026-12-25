package test.walk.sender;

import android.app.Activity;
import android.app.AutomaticZenRule;
import android.app.NotificationManager;
import android.content.ComponentName;
import android.content.Intent;
import android.media.ExifInterface;
import android.net.Uri;
import android.os.Bundle;
import android.service.notification.Condition;
import android.util.Log;
import java.io.InputStream;

/**
 * A test-only app, built only in the emulator workflow. With `m=read` it reads the uri itself and
 * logs whether the copy it got still carries a location (what Android hands an app that has no
 * location permission). Otherwise it shares the uri it is given (`u2`: a second one, as
 * ACTION_SEND_MULTIPLE). `p=1` is a plain share: the uris in the extra only, so the system makes
 * the clip and adds the read grant itself.
 */
public class S extends Activity {
    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        // m=dnd: an automatic Do Not Disturb rule of this app, switched on, like a schedule that is running.
        if ("dnd".equals(getIntent().getStringExtra("m"))) {
            try {
                NotificationManager nm = getSystemService(NotificationManager.class);
                Uri id = Uri.parse("condition://test.walk.sender/rule");
                String rule = nm.addAutomaticZenRule(new AutomaticZenRule("walk rule", null,
                    new ComponentName(this, S.class), id, null, NotificationManager.INTERRUPTION_FILTER_PRIORITY, true));
                nm.setAutomaticZenRuleState(rule, new Condition(id, "walk", Condition.STATE_TRUE));
                Log.i("WalkSender", "dnd rule on");
            } catch (Exception e) {
                Log.i("WalkSender", "dnd rule failed " + e.getClass().getSimpleName());
            }
            finish();
            return;
        }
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
        String second = getIntent().getStringExtra("u2");
        boolean plain = "1".equals(getIntent().getStringExtra("p"));
        Intent i = new Intent(second == null ? Intent.ACTION_SEND : Intent.ACTION_SEND_MULTIPLE);
        i.setType("image/jpeg");
        if (second == null) {
            i.putExtra(Intent.EXTRA_STREAM, uri);
        } else {
            i.putParcelableArrayListExtra(Intent.EXTRA_STREAM,
                new java.util.ArrayList<Uri>(java.util.Arrays.asList(uri, Uri.parse(second))));
        }
        if ("1".equals(getIntent().getStringExtra("c"))) {
            // The way a gallery shares: through the system share sheet, with a read grant.
            if (!plain) {
                i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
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
        if (!plain) {
            android.content.ClipData clip = android.content.ClipData.newRawUri("", uri);
            if (second != null) {
                clip.addItem(new android.content.ClipData.Item(Uri.parse(second)));
            }
            i.setClipData(clip);
        }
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
