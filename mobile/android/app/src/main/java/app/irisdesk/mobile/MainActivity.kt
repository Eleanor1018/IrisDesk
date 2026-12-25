package app.irisdesk.mobile

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle

class MainActivity : ComponentActivity() {
    private val model by viewModels<DeskModel>()
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        model.permission(it)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            val state = model.state.collectAsStateWithLifecycle().value
            val actions = remember(state.session) {
                model.actions(state.session) { permission.launch(LAN_PERMISSION) }
            }
            IrisDesk(state, actions)
        }
    }

    override fun onStart() {
        super.onStart()
        model.foreground()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) model.release()
    }

    override fun onStop() {
        if (isChangingConfigurations) model.release() else model.background()
        super.onStop()
    }
}
