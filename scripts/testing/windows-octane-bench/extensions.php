<?php

echo json_encode([
    'extensions' => get_loaded_extensions(),
    'zend' => get_loaded_extensions(true),
]);
