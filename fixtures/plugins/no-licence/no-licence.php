<?php
/*
Plugin Name: Quiet Footer
Description: Adds a line to the footer.
Version: 1.0
*/
add_action( 'wp_footer', function () {
	echo '<p class="quiet">Made quietly.</p>';
} );
