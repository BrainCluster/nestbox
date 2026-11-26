package org.nestbox.test.hello;

import android.app.Activity;
import android.os.Bundle;
import android.text.Editable;
import android.text.TextWatcher;
import android.util.Log;
import android.widget.EditText;

/**
 * One text field with the focus, for keyboard and clipboard tests: logs
 * its text on every change (tag NestboxText, "text: [...]").
 */
public class TextActivity extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        EditText field = new EditText(this);
        field.setHint("Type here");
        field.setTextSize(24);
        field.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence s, int start, int count, int after) {
            }

            @Override
            public void onTextChanged(CharSequence s, int start, int before, int count) {
            }

            @Override
            public void afterTextChanged(Editable s) {
                Log.i("NestboxText", "text: [" + s + "]");
            }
        });
        setContentView(field);
        field.requestFocus();
    }
}
