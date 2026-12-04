<?php
// Talks to the vendor's update server: never reimplemented.
class Pro_Widgets_Updater {
	public function __construct() {
		add_filter( 'pre_set_site_transient_update_plugins', array( $this, 'check' ) );
		add_filter( 'plugins_api', array( $this, 'info' ), 10, 3 );
	}
	public function check( $transient ) {
		return $transient;
	}
}
new Pro_Widgets_Updater();
