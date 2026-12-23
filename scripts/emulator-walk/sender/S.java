package test.walk.sender;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;

/** A test-only app, built only in the emulator workflow: shares the uri it is given, with no grant. */
public class S extends Activity {
    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("image/jpeg");
        i.putExtra(Intent.EXTRA_STREAM, Uri.parse(getIntent().getStringExtra("u")));
        i.setClassName("dev.anyleap.companion", "dev.anyleap.companion.ui.share.ShareActivity");
        startActivity(i);
        finish();
    }
}
