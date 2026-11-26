package org.nestbox.test.hello;

import android.app.Activity;
import android.os.Bundle;
import android.view.Gravity;
import android.widget.TextView;

/** Shows one line, so that a test can see it was installed and started. */
public class HelloActivity extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView text = new TextView(this);
        text.setText("Hello from an app installed by Nestbox");
        text.setTextSize(24);
        text.setGravity(Gravity.CENTER);
        setContentView(text);
    }
}
