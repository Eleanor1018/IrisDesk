package app.irisdesk.mobile

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.lifecycle.compose.collectAsStateWithLifecycle

class MainActivity : ComponentActivity() {
    private val model by viewModels<DeskModel>()
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        model.permission(it)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val actions = object : DeskActions by model {
            override fun connect(invite: String, server: String, hardware: Boolean, relay: Boolean) {
                model.connect(invite, server, hardware, relay)
                if (model.needsPermission) permission.launch(LAN_PERMISSION)
            }
        }
        setContent { IrisDesk(model.state.collectAsStateWithLifecycle().value, actions) }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) model.release()
    }

    override fun onStop() {
        if (isChangingConfigurations) model.release() else model.disconnect()
        super.onStop()
    }
}
